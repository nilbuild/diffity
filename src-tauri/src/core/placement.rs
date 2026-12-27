use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::{Duration, Instant};

use similar::{Algorithm, DiffOp};

use crate::core::diff::{self, Source, VIEWED_SNAPSHOT_MAX_BYTES};
use crate::core::error::Result;
use crate::core::git;
use crate::core::store::{current_scope, Store};
use crate::core::tree::is_binary;
use crate::core::types::{CodeState, NewThread, ReviewSession, Side, Thread, ThreadStatus, GENERAL_FILE_PATH, TREE_REF};

const PATH_COMMENT_PREFIX: &str = "__path__:";
const DIFF_DEADLINE: Duration = Duration::from_millis(200);
const MIN_SEARCH_CHARS: usize = 10;
const MAX_CLOSEST_LINES: usize = 200;
const MAX_GROWTH: usize = 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placement {
    pub start_line: u32,
    pub end_line: u32,
    pub code: CodeState,
}

fn lines_of(text: &str) -> Vec<&str> {
    let mut lines: Vec<&str> = text.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l)).collect();
    if lines.last() == Some(&"") {
        lines.pop();
    }
    lines
}

fn snippet_of(text: &str) -> Vec<&str> {
    text.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l)).collect()
}

fn find_unique(lines: &[&str], wanted: &[&str]) -> Option<usize> {
    let chars: usize = wanted.iter().map(|l| l.chars().filter(|c| !c.is_whitespace()).count()).sum();
    if wanted.is_empty() || chars < MIN_SEARCH_CHARS {
        return None;
    }
    let mut matches = lines.windows(wanted.len()).enumerate().filter(|(_, w)| *w == wanted).map(|(i, _)| i);
    let first = matches.next()?;
    matches.next().is_none().then_some(first)
}

fn words(line: &str) -> HashSet<&str> {
    line.split(|c: char| !c.is_alphanumeric() && c != '_').filter(|w| !w.is_empty()).collect()
}

fn closest(line: &str, candidates: &[&str]) -> Option<usize> {
    if candidates.len() > MAX_CLOSEST_LINES {
        return None;
    }
    let wanted = words(line);
    if wanted.is_empty() {
        return None;
    }
    let mut best: Option<(usize, usize, usize)> = None;
    for (i, candidate) in candidates.iter().enumerate() {
        let found = words(candidate);
        let shared = wanted.intersection(&found).count() * 2;
        let total = wanted.len() + found.len();
        if shared * 2 < total {
            continue;
        }
        if best.is_none_or(|(_, s, t)| shared * t > s * total) {
            best = Some((i, shared, total));
        }
    }
    best.map(|(i, _, _)| i)
}

fn placed(start: usize, len: usize, code: CodeState) -> Placement {
    Placement { start_line: start as u32 + 1, end_line: (start + len) as u32, code }
}

fn compare(old: &str, new: &str) -> Vec<DiffOp> {
    similar::capture_diff_slices_deadline(Algorithm::Patience, &lines_of(old), &lines_of(new), Some(Instant::now() + DIFF_DEADLINE))
}

pub fn map_lines(old: &str, new: &str, start_line: u32, end_line: u32) -> Option<Placement> {
    map_with(&compare(old, new), old, new, start_line, end_line)
}

fn map_with(ops: &[DiffOp], old: &str, new: &str, start_line: u32, end_line: u32) -> Option<Placement> {
    let old = lines_of(old);
    let new = lines_of(new);
    let (start, end) = ((start_line as usize).checked_sub(1)?, end_line as usize);
    let wanted = old.get(start..end).filter(|w| !w.is_empty())?;
    if new.is_empty() {
        return Some(Placement { start_line, end_line, code: CodeState::Removed });
    }
    let mut hits: Vec<usize> = Vec::new();
    let mut gap = 0;
    for op in ops {
        let (olds, news) = (op.old_range(), op.new_range());
        let (from, to) = (olds.start.max(start), olds.end.min(end));
        if from >= to {
            continue;
        }
        match op {
            DiffOp::Equal { .. } => hits.extend([news.start + from - olds.start, news.start + to - 1 - olds.start]),
            DiffOp::Replace { .. } if from == olds.start && to == olds.end && news.len() <= to - from + MAX_GROWTH => {
                hits.extend([news.start, news.end - 1]);
            }
            DiffOp::Replace { .. } => {
                for (i, line) in old.iter().enumerate().take(to).skip(from) {
                    let offset = closest(line, &new[news.clone()]).unwrap_or((i - olds.start).min(news.len() - 1));
                    hits.push(news.start + offset);
                }
            }
            _ => gap = news.start,
        }
    }
    if let (Some(first), Some(last)) = (hits.iter().min(), hits.iter().max()) {
        if new[*first..=*last] == *wanted {
            return Some(placed(*first, wanted.len(), CodeState::Same));
        }
    }
    if let Some(at) = find_unique(&new, wanted) {
        return Some(placed(at, wanted.len(), CodeState::Same));
    }
    match (hits.iter().min(), hits.iter().max()) {
        (Some(first), Some(last)) => Some(placed(*first, last - first + 1, CodeState::Changed)),
        _ => Some(placed(gap.min(new.len() - 1), 1, CodeState::Removed)),
    }
}

fn locate(content: &str, snippet: &str, start_line: u32, end_line: u32) -> Option<Placement> {
    let lines = lines_of(content);
    let wanted = snippet_of(snippet);
    let start = (start_line as usize).checked_sub(1)?;
    if lines.get(start..end_line as usize).is_some_and(|current| current == wanted) {
        return Some(Placement { start_line, end_line, code: CodeState::Same });
    }
    find_unique(&lines, &wanted).map(|at| placed(at, wanted.len(), CodeState::Same))
}

fn is_on_lines(file_path: &str, start_line: u32) -> bool {
    start_line > 0 && file_path != GENERAL_FILE_PATH && !file_path.starts_with(PATH_COMMENT_PREFIX)
}

fn source_for(repo: &Path, view: &str, side: Side) -> Option<Source> {
    if view == TREE_REF {
        return (side == Side::New).then_some(Source::WorkTree);
    }
    let plan = diff::plan(repo, view).ok()?;
    Some(match side {
        Side::Old => plan.old,
        Side::New => plan.new,
    })
}

fn object_spec(source: &Source, path: &str) -> Option<String> {
    if path.contains('\n') {
        return None;
    }
    match source {
        Source::Commit(sha) => Some(format!("{sha}:{path}")),
        Source::Index => Some(format!(":{path}")),
        Source::EmptyTree | Source::WorkTree => None,
    }
}

fn to_text(data: Vec<u8>) -> Option<String> {
    if data.len() > VIEWED_SNAPSHOT_MAX_BYTES || is_binary(&data) {
        return None;
    }
    Some(String::from_utf8_lossy(&data).into_owned())
}

type ViewSide = (String, bool);

pub fn place(repo: &Path, threads: &mut [(String, &mut Thread)]) {
    let mut sources: HashMap<ViewSide, Option<Source>> = HashMap::new();
    let mut specs: HashSet<String> = HashSet::new();
    let mut disk: HashMap<String, Option<String>> = HashMap::new();
    for (view, thread) in threads.iter() {
        if !is_on_lines(&thread.file_path, thread.start_line) || (thread.anchor_blob.is_none() && thread.anchor_content.is_none()) {
            continue;
        }
        let key = (view.clone(), thread.side == Side::Old);
        let source = sources.entry(key).or_insert_with(|| source_for(repo, view, thread.side));
        match source {
            Some(Source::WorkTree) => {
                disk.entry(thread.file_path.clone())
                    .or_insert_with(|| diff::read_source(repo, &Source::WorkTree, &thread.file_path).ok().flatten().and_then(to_text));
            }
            Some(source) => specs.extend(object_spec(source, &thread.file_path)),
            None => continue,
        }
        specs.extend(thread.anchor_blob.clone().filter(|b| b.chars().all(|c| c.is_ascii_hexdigit())));
    }
    if sources.values().all(Option::is_none) {
        return;
    }
    let specs: Vec<String> = specs.into_iter().collect();
    let objects: HashMap<String, Option<String>> = git::read_objects(repo, &specs)
        .unwrap_or_default()
        .into_iter()
        .map(|(spec, data)| (spec, to_text(data)))
        .collect();
    let object = |spec: &str| objects.get(spec).and_then(Option::as_deref);
    let mut compared: HashMap<(String, *const u8), Vec<DiffOp>> = HashMap::new();
    for (view, thread) in threads.iter_mut() {
        if !is_on_lines(&thread.file_path, thread.start_line) {
            continue;
        }
        let Some(Some(source)) = sources.get(&(view.clone(), thread.side == Side::Old)) else {
            continue;
        };
        let current = match source {
            Source::WorkTree => disk.get(&thread.file_path).and_then(Option::as_deref),
            source => object_spec(source, &thread.file_path).and_then(|spec| object(&spec)),
        };
        let Some(current) = current else {
            continue;
        };
        let from_blob = thread.anchor_blob.as_ref().and_then(|blob| {
            let old = object(blob)?;
            let ops = compared.entry((blob.clone(), current.as_ptr())).or_insert_with(|| compare(old, current));
            map_with(ops, old, current, thread.start_line, thread.end_line)
        });
        let placement = from_blob.or_else(|| locate(current, thread.anchor_content.as_deref()?, thread.start_line, thread.end_line));
        let Some(placement) = placement else {
            continue;
        };
        thread.start_line = placement.start_line;
        thread.end_line = placement.end_line;
        thread.code = placement.code;
    }
}

fn in_scope(session: &ReviewSession, scope: &str) -> bool {
    session.scope.is_empty() || session.scope == scope
}

pub fn place_rows(repo_path: &str, rows: &mut [(ReviewSession, Thread)]) {
    let scope = current_scope(repo_path);
    let mut items: Vec<(String, &mut Thread)> = rows
        .iter_mut()
        .filter(|(session, _)| in_scope(session, &scope))
        .map(|(session, thread)| (thread.view_ref.clone().unwrap_or_else(|| session.r#ref.clone()), thread))
        .collect();
    place(Path::new(repo_path), &mut items);
}

pub fn list_threads(store: &Store, session_id: &str, status: Option<ThreadStatus>) -> Result<Vec<Thread>> {
    let threads = store.list_threads(session_id, status)?;
    if threads.is_empty() {
        return Ok(threads);
    }
    let session = store.get_session_by_id(session_id)?;
    let mut rows: Vec<(ReviewSession, Thread)> = threads.into_iter().map(|t| (session.clone(), t)).collect();
    place_rows(&session.repo_path, &mut rows);
    Ok(rows.into_iter().map(|(_, thread)| thread).collect())
}

pub fn list_repo_threads(store: &Store, repo_path: &str) -> Result<Vec<(ReviewSession, Thread)>> {
    let mut rows = store.list_repo_threads(repo_path)?;
    place_rows(repo_path, &mut rows);
    Ok(rows)
}

pub fn placed_thread(store: &Store, thread: Thread) -> Result<Thread> {
    let session = store.get_session_by_id(&thread.session_id)?;
    let repo_path = session.repo_path.clone();
    let mut rows = [(session, thread)];
    place_rows(&repo_path, &mut rows);
    let [(_, thread)] = rows;
    Ok(thread)
}

pub fn snapshots(repo: &Path, specs: &[String]) -> HashMap<String, (String, String)> {
    git::read_objects(repo, specs)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(spec, data)| {
            let blob = diff::write_blob(repo, &data).ok()?;
            Some((spec, (blob, to_text(data)?)))
        })
        .collect()
}

pub fn lines_at(content: &str, start_line: u32, end_line: u32) -> Option<String> {
    let lines = lines_of(content);
    let found = lines.get((start_line as usize).checked_sub(1)?..end_line as usize)?;
    (!found.is_empty()).then(|| found.join("\n"))
}

pub fn anchor(repo: &Path, view: &str, input: &mut NewThread) {
    input.anchor_blob = None;
    if !is_on_lines(&input.file_path, input.start_line) || input.end_line < input.start_line {
        return;
    }
    let Some(source) = source_for(repo, view, input.side) else {
        return;
    };
    let Some(content) = diff::read_source(repo, &source, &input.file_path).ok().flatten().and_then(to_text) else {
        return;
    };
    match input.anchor_content.as_deref().filter(|a| !a.is_empty()) {
        Some(snippet) => {
            let Some(at) = locate(&content, snippet, input.start_line, input.end_line) else {
                return;
            };
            input.start_line = at.start_line;
            input.end_line = at.end_line;
        }
        None => input.anchor_content = lines_at(&content, input.start_line, input.end_line),
    }
    input.anchor_blob = diff::write_blob(repo, content.as_bytes()).ok();
}

pub fn create_thread(store: &Store, mut input: NewThread) -> Result<Thread> {
    let session = store.get_session_by_id(&input.session_id)?;
    let view = input.view_ref.clone().unwrap_or(session.r#ref);
    anchor(Path::new(&session.repo_path), &view, &mut input);
    store.create_thread(&input)
}

#[cfg(test)]
mod tests {
    use super::*;

    const OLD: &str = "fn main() {\n    let port = 3000;\n    let host = \"localhost\";\n    start_server(host, port);\n}\n";

    fn at(new: &str, start: u32, end: u32) -> (u32, u32, CodeState) {
        let p = map_lines(OLD, new, start, end).unwrap();
        (p.start_line, p.end_line, p.code)
    }

    #[test]
    fn follows_code_when_lines_are_added_or_removed_above() {
        assert_eq!(at(&format!("use std::io;\n\n{OLD}"), 3, 4), (5, 6, CodeState::Same));
        assert_eq!(at(&OLD.replace("    let port = 3000;\n", ""), 4, 4), (3, 3, CodeState::Same));
        assert_eq!(at(OLD, 2, 2), (2, 2, CodeState::Same));
    }

    #[test]
    fn stays_on_an_edited_line() {
        assert_eq!(at(&OLD.replace("3000", "8080"), 2, 2), (2, 2, CodeState::Changed));
        let grown = OLD.replace("    let port = 3000;\n", "    let extra = load();\n    check(extra);\n    let port = 8080;\n");
        assert_eq!(at(&grown, 2, 2), (2, 4, CodeState::Changed));
        let rewritten = OLD.replace("3000;\n    let host = \"localhost\"", "8080;\n    let host = \"0.0.0.0\"");
        assert_eq!(at(&rewritten, 3, 3), (3, 3, CodeState::Changed));
    }

    #[test]
    fn covers_lines_added_inside_the_range() {
        let new = OLD.replace("    start_server", "    log(host);\n    start_server");
        assert_eq!(at(&new, 3, 4), (3, 5, CodeState::Changed));
    }

    #[test]
    fn marks_deleted_code_as_removed() {
        assert_eq!(at(&OLD.replace("    let host = \"localhost\";\n", ""), 3, 3), (3, 3, CodeState::Removed));
        assert_eq!(at("", 3, 3), (3, 3, CodeState::Removed));
    }

    #[test]
    fn finds_code_moved_elsewhere_in_the_file() {
        let without = OLD.replace("    let host = \"localhost\";\n", "");
        assert_eq!(at(&format!("{without}\nfn other() {{\n    let host = \"localhost\";\n}}\n"), 3, 3), (7, 7, CodeState::Same));
    }

    #[test]
    fn never_jumps_to_a_short_or_repeated_line() {
        assert_eq!(locate("a\n}\nb\n", "}", 1, 1), None);
        assert_eq!(locate("start_server();\nx\nstart_server();\n", "start_server();", 2, 2), None);
        assert_eq!(locate("x\nstart_server();\n", "start_server();", 1, 1).unwrap().start_line, 2);
    }

    #[test]
    fn ignores_line_ending_changes() {
        assert_eq!(at(&OLD.replace('\n', "\r\n"), 3, 4), (3, 4, CodeState::Same));
    }

    #[test]
    fn rejects_lines_outside_the_snapshot() {
        assert_eq!(map_lines(OLD, OLD, 9, 9), None);
        assert_eq!(map_lines(OLD, OLD, 0, 0), None);
    }
}
