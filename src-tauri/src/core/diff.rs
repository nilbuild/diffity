use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::time::UNIX_EPOCH;

use base64::Engine;
use sha2::{Digest, Sha256};

use crate::core::diffignore::DiffIgnore;
use crate::core::error::{AppError, Result};
use crate::core::git::{self, EMPTY_TREE_SHA};
use crate::core::tree::{is_binary, resolve_in_repo, MAX_BASE64_BYTES};
use crate::core::types::{BinarySide, BinaryVersions, DiffFileSummary, DiffResult, FileStatus, FileVersions, ResolvedRef, Side};

pub const WORKING_TREE_REFS: [&str; 4] = ["work", ".", "staged", "unstaged"];

/// Where one side of a diff reads file contents from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    Commit(String),
    EmptyTree,
    Index,
    WorkTree,
}

/// A ref string turned into concrete `git diff` arguments.
#[derive(Clone, Debug)]
pub struct DiffPlan {
    pub resolved: ResolvedRef,
    pub args: Vec<String>,
    pub include_untracked: bool,
    pub old: Source,
    pub new: Source,
    /// Trailing pathspecs (`.diffityignore` exclusions), after `--`.
    pub pathspec: Vec<String>,
}

fn split_range<'a>(r: &'a str, sep: &str) -> Option<(&'a str, &'a str)> {
    let idx = r.find(sep)?;
    let left = &r[..idx];
    let right = &r[idx + sep.len()..];
    Some((
        if left.is_empty() { "HEAD" } else { left },
        if right.is_empty() { "HEAD" } else { right },
    ))
}

fn verify(repo: &Path, rev: &str) -> Result<String> {
    git::verify_commit(repo, rev)?.ok_or_else(|| AppError::invalid_ref(format!("unknown revision '{rev}'")))
}

/// `<sha>~1` / `<sha>^` of a root commit has no parent; those ranges diff the commit against the empty tree.
fn root_parent_of(repo: &Path, left: &str) -> Result<Option<String>> {
    let Some(child) = left.strip_suffix("~1").or_else(|| left.strip_suffix('^')) else {
        return Ok(None);
    };
    let Some(sha) = git::verify_commit(repo, child)? else {
        return Ok(None);
    };
    let parents = git::run_trim(repo, &["rev-list", "--parents", "-n1", &sha])?;
    if parents.split_whitespace().count() > 1 {
        return Ok(None);
    }
    Ok(Some(sha))
}

fn root_commit_plan(r: &str, sha: String) -> DiffPlan {
    DiffPlan {
        resolved: ResolvedRef {
            r#ref: r.to_string(),
            label: r.to_string(),
            can_revert: false,
            can_edit: false,
            base_sha: None,
            head_sha: Some(sha.clone()),
        },
        args: vec![EMPTY_TREE_SHA.to_string(), sha.clone()],
        include_untracked: false,
        old: Source::EmptyTree,
        new: Source::Commit(sha),
        pathspec: Vec::new(),
    }
}

fn range_plan(repo: &Path, r: &str, left: &str, right: &str, symmetric: bool) -> Result<DiffPlan> {
    if git::verify_commit(repo, left)?.is_none() {
        if let Some(root) = root_parent_of(repo, left)? {
            let right_sha = verify(repo, right)?;
            if right_sha == root {
                return Ok(root_commit_plan(r, root));
            }
        }
    }
    let left_sha = verify(repo, left)?;
    let right_sha = verify(repo, right)?;
    let mut base = git::merge_base(repo, &left_sha, &right_sha)?
        .ok_or_else(|| AppError::invalid_ref(format!("'{left}' and '{right}' have no common ancestor")))?;
    if symmetric && base == right_sha && left_sha != right_sha {
        if let Some(fork) = git::merged_fork_point(repo, &left_sha, &right_sha)? {
            base = fork;
        }
    }
    Ok(DiffPlan {
        resolved: ResolvedRef {
            r#ref: r.to_string(),
            label: r.to_string(),
            can_revert: false,
            can_edit: false,
            base_sha: Some(base.clone()),
            head_sha: Some(right_sha.clone()),
        },
        args: vec![base.clone(), right_sha.clone()],
        include_untracked: false,
        old: Source::Commit(base),
        new: Source::Commit(right_sha),
        pathspec: Vec::new(),
    })
}

/// Resolves a ref string (`work`, `.`, `staged`, `unstaged`, `<ref>`, `<a>..<b>`, `<a>...<b>`).
///
/// - `work`/`.`: HEAD vs working tree, including untracked files.
/// - `staged`: HEAD vs index. `unstaged`: index vs working tree, including untracked files.
/// - `<ref>`: merge-base(ref, HEAD) vs working tree, including untracked files.
/// - `<a>..<b>` and `<a>...<b>`: merge-base(a, b) vs b. For `...`, a `b` already merged into `a` diffs from where
///   it forked, so a merged PR still shows its changes.
///
/// Repos without commits diff against the empty tree.
pub fn plan(repo: &Path, r: &str) -> Result<DiffPlan> {
    let mut plan = build_plan(repo, r)?;
    plan.resolved.can_edit = match &plan.new {
        Source::WorkTree => true,
        Source::Commit(sha) => git::head_sha(repo)?.as_deref() == Some(sha.as_str()),
        _ => false,
    };
    Ok(plan)
}

fn build_plan(repo: &Path, r: &str) -> Result<DiffPlan> {
    git::require_repo(repo)?;
    let r = r.trim();
    if r.is_empty() {
        return Err(AppError::invalid_ref("empty ref"));
    }
    let head = git::head_sha(repo)?;
    let base_source = head.clone().map(Source::Commit).unwrap_or(Source::EmptyTree);
    let base_arg = head.clone().unwrap_or_else(|| EMPTY_TREE_SHA.to_string());
    let working = |label: &str, args: Vec<String>, untracked: bool, old: Source, new: Source| DiffPlan {
        resolved: ResolvedRef {
            r#ref: r.to_string(),
            label: label.to_string(),
            can_revert: true,
            can_edit: false,
            base_sha: head.clone(),
            head_sha: head.clone(),
        },
        args,
        include_untracked: untracked,
        old,
        new,
        pathspec: Vec::new(),
    };
    match r {
        "work" | "." => {
            return Ok(working(
                "Uncommitted changes",
                vec![base_arg],
                true,
                base_source,
                Source::WorkTree,
            ))
        }
        "staged" => {
            return Ok(working(
                "Staged changes",
                vec!["--cached".to_string(), base_arg],
                false,
                base_source,
                Source::Index,
            ))
        }
        "unstaged" => {
            return Ok(working("Unstaged changes", vec![], true, Source::Index, Source::WorkTree))
        }
        _ => {}
    }
    if let Some((left, right)) = split_range(r, "...") {
        return range_plan(repo, r, left, right, true);
    }
    if let Some((left, right)) = split_range(r, "..") {
        return range_plan(repo, r, left, right, false);
    }
    let sha = verify(repo, r)?;
    let Some(head) = head else {
        return Err(AppError::invalid_ref("repository has no commits"));
    };
    let base = git::merge_base(repo, &sha, "HEAD")?.unwrap_or(sha);
    Ok(DiffPlan {
        resolved: ResolvedRef {
            r#ref: r.to_string(),
            label: format!("Changes from {r}"),
            can_revert: false,
            can_edit: false,
            base_sha: Some(base.clone()),
            head_sha: Some(head),
        },
        args: vec![base.clone()],
        include_untracked: true,
        old: Source::Commit(base),
        new: Source::WorkTree,
        pathspec: Vec::new(),
    })
}

pub fn resolve_ref(repo: &Path, r: &str) -> Result<ResolvedRef> {
    Ok(plan(repo, r)?.resolved)
}

/// Whether the newer side of `r` is part of what's checked out (HEAD or a commit before it), so its files are on disk
/// and an agent can change them in the working copy. False for a branch or pull request that isn't checked out.
pub fn in_checkout(repo: &Path, r: &str) -> Result<bool> {
    let Some(head) = resolve_ref(repo, r)?.head_sha else {
        return Ok(false);
    };
    Ok(git::run_opt(repo, &["merge-base", "--is-ancestor", &head, "HEAD"])?.is_some())
}

fn diff_args<'a>(plan: &'a DiffPlan, extra: &[&'a str], ignore_whitespace: bool) -> Vec<&'a str> {
    let mut args = vec![
        "diff",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        "--no-relative",
        "--src-prefix=a/",
        "--dst-prefix=b/",
        "-M",
    ];
    if ignore_whitespace {
        args.push("-w");
    }
    args.extend_from_slice(extra);
    args.extend(plan.args.iter().map(String::as_str));
    if !plan.pathspec.is_empty() {
        args.push("--");
        args.extend(plan.pathspec.iter().map(String::as_str));
    }
    args
}

fn untracked_for(repo: &Path, plan: &DiffPlan) -> Result<Vec<String>> {
    if !plan.include_untracked {
        return Ok(Vec::new());
    }
    Ok(git::untracked_files(repo)?
        .into_iter()
        .filter(|f| !f.ends_with('/'))
        .collect())
}

/// Per-file patches bigger than this are left out of `get_diff` (the file keeps its header, `patch_omitted` is set)
/// and fetched on demand with `get_file_patch`, so one huge file never inflates the whole view.
pub const LARGE_FILE_PATCH_BYTES: usize = 256 * 1024;

/// An untracked file as `git diff --no-index /dev/null <file>` would print it, built in-process: one git process
/// per untracked file cost ~10ms each (2s for 200 files).
fn untracked_entry(repo: &Path, file: &str) -> (DiffFileSummary, String) {
    let full = repo.join(file);
    let meta = std::fs::symlink_metadata(&full).ok();
    let is_link = meta.as_ref().is_some_and(|m| m.file_type().is_symlink());
    let data = if is_link {
        std::fs::read_link(&full)
            .map(|target| target.to_string_lossy().into_owned().into_bytes())
            .unwrap_or_default()
    } else {
        std::fs::read(&full).unwrap_or_default()
    };
    let mode = if is_link {
        "120000"
    } else if meta.as_ref().is_some_and(is_executable) {
        "100755"
    } else {
        "100644"
    };
    let binary = is_binary(&data);
    let summary = DiffFileSummary {
        path: file.to_string(),
        old_path: None,
        status: FileStatus::Untracked,
        additions: if binary { 0 } else { count_lines(&data) },
        deletions: 0,
        binary,
        old_line_count: None,
        patch_omitted: false,
    };
    (summary, synth_new_file_patch(file, &data, mode, binary))
}

#[cfg(unix)]
fn is_executable(meta: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    meta.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn is_executable(_meta: &std::fs::Metadata) -> bool {
    false
}

fn synth_new_file_patch(path: &str, data: &[u8], mode: &str, binary: bool) -> String {
    let mut out = format!("diff --git a/{path} b/{path}\nnew file mode {mode}\n");
    if data.is_empty() {
        return out;
    }
    if binary {
        out.push_str(&format!("Binary files /dev/null and b/{path} differ\n"));
        return out;
    }
    let text = String::from_utf8_lossy(data);
    let lines = count_lines(data);
    out.reserve(text.len() + lines as usize + 64);
    out.push_str(&format!("--- /dev/null\n+++ b/{path}\n"));
    if lines == 1 {
        out.push_str("@@ -0,0 +1 @@\n");
    } else {
        out.push_str(&format!("@@ -0,0 +1,{lines} @@\n"));
    }
    for line in text.split_inclusive('\n') {
        out.push('+');
        out.push_str(line);
    }
    if !text.ends_with('\n') {
        out.push_str("\n\\ No newline at end of file\n");
    }
    out
}

/// Start offsets of each `diff --git` section of a patch.
fn section_starts(patch: &str) -> Vec<usize> {
    let mut starts = Vec::new();
    if patch.starts_with("diff --git ") {
        starts.push(0);
    }
    let mut from = 0;
    while let Some(i) = patch[from..].find("\ndiff --git ") {
        starts.push(from + i + 1);
        from += i + 1;
    }
    starts
}

/// The summary a section belongs to, read from its `diff --git a/… b/<path>` line.
fn section_owner(header: &str, index: &HashMap<&str, usize>) -> Option<usize> {
    let mut from = 0;
    while let Some(i) = header[from..].find(" b/") {
        let candidate = &header[from + i + 3..];
        if let Some(found) = index.get(candidate) {
            return Some(*found);
        }
        from += i + 3;
    }
    None
}

/// Appends `patch` to `out`, replacing every section over `limit` bytes by its header (everything before the first
/// hunk) and flagging the owning summary as `patch_omitted`.
fn push_trimmed(out: &mut String, patch: &str, files: &mut [DiffFileSummary], index: &HashMap<&str, usize>, limit: usize) {
    let starts = section_starts(patch);
    if starts.is_empty() {
        out.push_str(patch);
        return;
    }
    out.push_str(&patch[..starts[0]]);
    for (n, start) in starts.iter().enumerate() {
        let end = starts.get(n + 1).copied().unwrap_or(patch.len());
        let section = &patch[*start..end];
        if section.len() <= limit {
            out.push_str(section);
            continue;
        }
        let header_line = section.lines().next().unwrap_or("");
        let Some(owner) = section_owner(header_line, index) else {
            out.push_str(section);
            continue;
        };
        let header_end = section.find("\n@@ ").map(|i| i + 1).unwrap_or(section.len());
        out.push_str(&section[..header_end]);
        if !out.ends_with('\n') {
            out.push('\n');
        }
        files[owner].patch_omitted = true;
    }
}

fn parse_name_status(bytes: &[u8]) -> Vec<(FileStatus, Option<String>, String)> {
    let tokens = git::split_nul(bytes);
    let mut out = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        let code = tokens[i].as_str();
        i += 1;
        let letter = code.chars().next().unwrap_or('M');
        if letter == 'R' || letter == 'C' {
            if i + 1 >= tokens.len() {
                break;
            }
            let old = tokens[i].clone();
            let new = tokens[i + 1].clone();
            i += 2;
            let status = if letter == 'R' { FileStatus::Renamed } else { FileStatus::Copied };
            out.push((status, Some(old), new));
            continue;
        }
        let Some(path) = tokens.get(i).cloned() else {
            break;
        };
        i += 1;
        let status = match letter {
            'A' => FileStatus::Added,
            'D' => FileStatus::Deleted,
            _ => FileStatus::Modified,
        };
        out.push((status, None, path));
    }
    out
}

fn parse_numstat(bytes: &[u8]) -> HashMap<String, (u32, u32, bool)> {
    let tokens = git::split_nul(bytes);
    let mut map = HashMap::new();
    let mut i = 0;
    while i < tokens.len() {
        let mut parts = tokens[i].splitn(3, '\t');
        i += 1;
        let adds = parts.next().unwrap_or("");
        let dels = parts.next().unwrap_or("");
        let mut path = parts.next().unwrap_or("").to_string();
        if path.is_empty() {
            if i + 1 >= tokens.len() {
                break;
            }
            path = tokens[i + 1].clone();
            i += 2;
        }
        let binary = adds == "-" && dels == "-";
        map.insert(path, (adds.parse().unwrap_or(0), dels.parse().unwrap_or(0), binary));
    }
    map
}

fn count_lines(data: &[u8]) -> u32 {
    if data.is_empty() {
        return 0;
    }
    let newlines = data.iter().filter(|b| **b == b'\n').count() as u32;
    if data.last() == Some(&b'\n') {
        return newlines;
    }
    newlines + 1
}

fn file_summaries(repo: &Path, plan: &DiffPlan, ignore_whitespace: bool) -> Result<Vec<DiffFileSummary>> {
    let (ns, num) = std::thread::scope(|scope| {
        let ns = scope.spawn(|| git::run_bytes(repo, &diff_args(plan, &["--name-status", "-z"], false)));
        let num = git::run_bytes(repo, &diff_args(plan, &["--numstat", "-z"], ignore_whitespace));
        (joined(ns), num)
    });
    let (ns, num) = (ns?, num?);
    let counts = parse_numstat(&num);
    let files: Vec<DiffFileSummary> = parse_name_status(&ns)
        .into_iter()
        .map(|(status, old_path, path)| {
            let (additions, deletions, binary) = counts.get(&path).copied().unwrap_or((0, 0, false));
            DiffFileSummary {
                path,
                old_path,
                status,
                additions,
                deletions,
                binary,
                old_line_count: None,
                patch_omitted: false,
            }
        })
        .collect();
    Ok(files)
}

fn fingerprint_with(repo: &Path, plan: &DiffPlan, untracked: &[String], rules_hash: &str) -> Result<String> {
    let (stat, names) = std::thread::scope(|scope| {
        let names = scope.spawn(|| {
            if plan.new != Source::WorkTree {
                return Ok(Vec::new());
            }
            git::run_bytes(repo, &diff_args(plan, &["--name-only", "-z"], false))
        });
        let stat = git::run_bytes(repo, &diff_args(plan, &["--stat"], false));
        (stat, joined(names))
    });
    let (stat, names) = (stat?, names?);
    let mut hasher = Sha256::new();
    hasher.update(&stat);
    hasher.update([0u8]);
    for f in untracked {
        hasher.update(f.as_bytes());
        hasher.update([0u8]);
    }
    hasher.update(rules_hash.as_bytes());
    hasher.update([0u8]);
    hasher.update(git::head_sha(repo)?.unwrap_or_default().as_bytes());
    if plan.new == Source::WorkTree {
        let mut paths = git::split_nul(&names);
        paths.extend(untracked.iter().cloned());
        for p in paths {
            let Ok(meta) = std::fs::symlink_metadata(repo.join(&p)) else {
                continue;
            };
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            hasher.update(format!("{p}:{}:{mtime}\0", meta.len()).as_bytes());
        }
    }
    Ok(format!("{:x}", hasher.finalize()))
}

/// Working-tree files over this size count by size and time instead of being read for `content_id`.
const MAX_HASHED_BYTES: u64 = 16 * 1024 * 1024;

/// What a working-tree file would be stored as, or a stand-in when it isn't a regular file of a sensible size.
/// `None` when git has to hash it.
fn unhashed_side(repo: &Path, path: &str) -> Option<String> {
    let full = repo.join(path);
    let Ok(meta) = std::fs::symlink_metadata(&full) else {
        return Some("gone".into());
    };
    if meta.file_type().is_symlink() {
        let target = std::fs::read_link(&full).unwrap_or_default().to_string_lossy().into_owned();
        return Some(git::run_with_stdin(repo, &["hash-object", "--stdin"], target.as_bytes()).ok()?.trim().to_string());
    }
    if !meta.is_file() {
        return Some("directory".into());
    }
    if meta.len() > MAX_HASHED_BYTES || path.contains(['\n', '"']) {
        return Some(format!("{}:{:?}", meta.len(), meta.modified().ok()));
    }
    None
}

/// See `DiffResult::content_id`: a hash over every changed file's blob before and after.
fn content_id(repo: &Path, plan: &DiffPlan, untracked: &[String], hidden: &Hidden) -> Result<String> {
    let raw = git::run_bytes(repo, &diff_args(plan, &["--raw", "--no-abbrev", "--no-renames", "-z"], false))?;
    let fields = git::split_nul(&raw);
    // path → (blob before, blob after); `None` after means the working tree holds something git hasn't stored yet.
    let mut changes: BTreeMap<String, (String, Option<String>)> = BTreeMap::new();
    for [info, path] in fields.as_chunks::<2>().0 {
        let info: Vec<&str> = info.split(' ').collect();
        let &[_, _, old, new, status] = info.as_slice() else {
            continue;
        };
        if hidden.drop_after.as_ref().is_some_and(|drop| drop.contains(path)) {
            continue;
        }
        let unknown = !status.starts_with('D') && new.bytes().all(|b| b == b'0');
        let blob = |sha: &str| if sha.bytes().all(|b| b == b'0') { String::new() } else { sha.to_string() };
        changes.insert(path.clone(), (blob(old), (!unknown).then(|| blob(new))));
    }
    for path in untracked {
        changes.insert(path.clone(), (String::new(), None));
    }
    let mut to_hash = Vec::new();
    for (path, (_, new)) in changes.iter_mut().filter(|(_, (_, new))| new.is_none()) {
        *new = unhashed_side(repo, path);
        if new.is_none() {
            to_hash.push(path.clone());
        }
    }
    if !to_hash.is_empty() {
        let hashes = git::run_with_stdin(repo, &["hash-object", "--stdin-paths"], to_hash.join("\n").as_bytes())?;
        for (path, hash) in to_hash.iter().zip(hashes.lines()) {
            if let Some((_, new)) = changes.get_mut(path) {
                *new = Some(hash.to_string());
            }
        }
    }
    let mut hasher = Sha256::new();
    for (path, (old, new)) in &changes {
        hasher.update(format!("{path}\0{old}\0{}\0", new.as_deref().unwrap_or_default()).as_bytes());
    }
    Ok(format!("{:x}", hasher.finalize()))
}

/// Above this many bytes of exclusion pathspecs, ignored files are dropped from the patch afterwards instead.
const MAX_PATHSPEC_BYTES: usize = 256 * 1024;

#[derive(Default)]
struct Hidden {
    paths: Vec<String>,
    /// Set when the exclusions were too many for the command line: filter these out of git's output instead.
    drop_after: Option<HashSet<String>>,
}

/// Applies the `.diffityignore` rules: drops ignored untracked files and excludes ignored tracked files from every
/// later `git diff` of `plan` with pathspecs, so their patches are never generated.
fn apply_ignore(repo: &Path, plan: &mut DiffPlan, untracked: &mut Vec<String>, rules: &DiffIgnore) -> Result<Hidden> {
    if rules.is_empty() {
        return Ok(Hidden::default());
    }
    let names = git::run_bytes(repo, &diff_args(plan, &["--name-status", "-z"], false))?;
    let mut hidden = Vec::new();
    let mut specs = BTreeSet::new();
    for (_, old_path, path) in parse_name_status(&names) {
        if !rules.is_ignored(&path, false) {
            continue;
        }
        specs.insert(rules.exclusion_for(&path));
        if let Some(old) = old_path {
            specs.insert(old);
        }
        hidden.push(path);
    }
    untracked.retain(|f| {
        if !rules.is_ignored(f, false) {
            return true;
        }
        hidden.push(f.clone());
        false
    });
    let bytes: usize = specs.iter().map(|s| s.len() + 24).sum();
    if bytes > MAX_PATHSPEC_BYTES {
        let drop = hidden.iter().cloned().collect();
        return Ok(Hidden {
            paths: hidden,
            drop_after: Some(drop),
        });
    }
    plan.pathspec = specs
        .into_iter()
        .map(|s| format!(":(top,exclude,literal){s}"))
        .collect();
    Ok(Hidden {
        paths: hidden,
        drop_after: None,
    })
}

/// Removes the sections of `patch` that belong to `drop`.
fn drop_sections(patch: String, drop: &HashSet<String>) -> String {
    let starts = section_starts(&patch);
    if starts.is_empty() {
        return patch;
    }
    let index: HashMap<&str, usize> = drop.iter().map(|p| (p.as_str(), 0)).collect();
    let mut out = String::with_capacity(patch.len());
    out.push_str(&patch[..starts[0]]);
    for (n, start) in starts.iter().enumerate() {
        let end = starts.get(n + 1).copied().unwrap_or(patch.len());
        let section = &patch[*start..end];
        let header = section.lines().next().unwrap_or("");
        if section_owner(header, &index).is_some() {
            continue;
        }
        out.push_str(section);
    }
    out
}

pub fn commit_files(repo: &Path, sha: &str) -> Result<(Vec<DiffFileSummary>, u32)> {
    let plan = plan(repo, &format!("{sha}~1..{sha}"))?;
    let rules = DiffIgnore::load(repo)?;
    let mut files = file_summaries(repo, &plan, false)?;
    let before = files.len();
    files.retain(|f| !rules.is_ignored(&f.path, false));
    let hidden = (before - files.len()) as u32;
    Ok((files, hidden))
}

/// Cheap change detector: sha256 of `git diff --stat`, the untracked list, HEAD, working-tree file stats and the
/// ignore rules. Files hidden by `.diffityignore` do not count.
/// Matches the `fingerprint` of `get_diff_with` for the same ref and `show_ignored`.
/// Applies `.diffityignore`. Errors when the ref no longer resolves.
pub fn diff_is_empty(repo: &Path, r: &str) -> Result<bool> {
    let mut plan = plan(repo, r)?;
    let mut untracked = untracked_for(repo, &plan)?;
    apply_ignore(repo, &mut plan, &mut untracked, &DiffIgnore::load(repo)?)?;
    if !untracked.is_empty() {
        return Ok(false);
    }
    Ok(git::run_bytes(repo, &diff_args(&plan, &["--name-only", "-z"], false))?.is_empty())
}

pub fn diff_fingerprint(repo: &Path, r: &str, show_ignored: bool) -> Result<String> {
    let mut plan = plan(repo, r)?;
    let mut untracked = untracked_for(repo, &plan)?;
    let rules = if show_ignored {
        DiffIgnore::none()
    } else {
        DiffIgnore::load(repo)?
    };
    apply_ignore(repo, &mut plan, &mut untracked, &rules)?;
    fingerprint_with(repo, &plan, &untracked, rules.rules_hash())
}

pub const DEFAULT_CONTEXT_LINES: u32 = 3;
const MAX_CONTEXT_LINES: u32 = 100;

fn unified_arg(context_lines: u32) -> String {
    format!("-U{}", context_lines.clamp(1, MAX_CONTEXT_LINES))
}

pub struct DiffOptions {
    pub ignore_whitespace: bool,
    pub context_lines: u32,
    /// Include files `.diffityignore` hides.
    pub show_ignored: bool,
    /// Per-file patch size above which the patch is withheld (see `LARGE_FILE_PATCH_BYTES`).
    pub limit: usize,
}

impl DiffOptions {
    pub fn new(ignore_whitespace: bool) -> DiffOptions {
        DiffOptions {
            ignore_whitespace,
            context_lines: DEFAULT_CONTEXT_LINES,
            show_ignored: false,
            limit: LARGE_FILE_PATCH_BYTES,
        }
    }
}

/// Full diff for a ref: unified patch (untracked files appended), per-file summaries and fingerprint. The git calls
/// run in parallel; sections over `LARGE_FILE_PATCH_BYTES` are withheld (see `get_file_patch`) and files hidden by
/// `.diffityignore` are left out.
pub fn get_diff(repo: &Path, r: &str, ignore_whitespace: bool) -> Result<DiffResult> {
    get_diff_with(repo, r, &DiffOptions::new(ignore_whitespace))
}

fn joined<T>(handle: std::thread::ScopedJoinHandle<'_, Result<T>>) -> Result<T> {
    handle.join().unwrap_or_else(|_| Err(AppError::internal("git thread panicked")))
}

pub fn get_diff_with_limit(repo: &Path, r: &str, ignore_whitespace: bool, limit: usize) -> Result<DiffResult> {
    get_diff_with(
        repo,
        r,
        &DiffOptions {
            limit,
            ..DiffOptions::new(ignore_whitespace)
        },
    )
}

pub fn get_diff_with(repo: &Path, r: &str, opts: &DiffOptions) -> Result<DiffResult> {
    let ignore_whitespace = opts.ignore_whitespace;
    let unified = unified_arg(opts.context_lines);
    let limit = opts.limit;
    let mut plan = plan(repo, r)?;
    let mut untracked = untracked_for(repo, &plan)?;
    let rules = if opts.show_ignored {
        DiffIgnore::none()
    } else {
        DiffIgnore::load(repo)?
    };
    let hidden = apply_ignore(repo, &mut plan, &mut untracked, &rules)?;
    // Taken before the patch: an edit landing in between then shows as stale (one extra refresh)
    // instead of being missed.
    let fingerprint = fingerprint_with(repo, &plan, &untracked, rules.rules_hash())?;
    let (tracked_patch, files, untracked_entries, content_id) = std::thread::scope(|scope| {
        let content_id = scope.spawn(|| content_id(repo, &plan, &untracked, &hidden));
        let patch = scope.spawn(|| git::run(repo, &diff_args(&plan, &[&unified], ignore_whitespace)));
        let entries = scope.spawn(|| Ok(untracked.iter().map(|f| untracked_entry(repo, f)).collect::<Vec<_>>()));
        let files = file_summaries(repo, &plan, ignore_whitespace).and_then(|mut files| {
            if let Some(drop) = &hidden.drop_after {
                files.retain(|f| !drop.contains(&f.path));
            }
            fill_old_line_counts(repo, &plan, &mut files)?;
            Ok(files)
        });
        (joined(patch), files, joined(entries), joined(content_id))
    });
    let mut tracked_patch = tracked_patch?;
    if let Some(drop) = &hidden.drop_after {
        tracked_patch = drop_sections(tracked_patch, drop);
    }
    let mut files = files?;
    let untracked_entries: Vec<(DiffFileSummary, String)> = untracked_entries?;

    let tracked_count = files.len();
    let mut untracked_patches = Vec::with_capacity(untracked_entries.len());
    for (summary, patch) in untracked_entries {
        files.push(summary);
        untracked_patches.push(patch);
    }

    let paths: Vec<String> = files.iter().map(|f| f.path.clone()).collect();
    let index: HashMap<&str, usize> = paths.iter().enumerate().map(|(i, p)| (p.as_str(), i)).collect();
    let mut patch = String::with_capacity(tracked_patch.len().min(limit * 64));
    push_trimmed(&mut patch, &tracked_patch, &mut files, &index, limit);
    drop(tracked_patch);
    for (offset, p) in untracked_patches.iter().enumerate() {
        if p.is_empty() {
            continue;
        }
        if !patch.is_empty() && !patch.ends_with('\n') {
            patch.push('\n');
        }
        if p.len() > limit {
            let header_end = p.find("\n@@ ").map(|i| i + 1).unwrap_or(p.len());
            patch.push_str(&p[..header_end]);
            files[tracked_count + offset].patch_omitted = true;
            continue;
        }
        patch.push_str(p);
    }
    Ok(DiffResult {
        resolved: plan.resolved,
        files,
        patch,
        fingerprint,
        // A file that vanishes while it is read only costs the id, not the diff.
        content_id: content_id.unwrap_or_default(),
        hidden_files: hidden.paths,
    })
}

/// The full patch of one file for a ref (used for files `get_diff` withheld as too large).
pub fn get_file_patch(
    repo: &Path,
    r: &str,
    path: &str,
    old_path: Option<&str>,
    ignore_whitespace: bool,
    context_lines: u32,
) -> Result<String> {
    let plan = plan(repo, r)?;
    if plan.include_untracked && untracked_for(repo, &plan)?.iter().any(|f| f == path) {
        return Ok(untracked_entry(repo, path).1);
    }
    let unified = unified_arg(context_lines);
    let mut args = diff_args(&plan, &[&unified], ignore_whitespace);
    args.push("--");
    if let Some(old) = old_path.filter(|old| *old != path) {
        args.push(old);
    }
    args.push(path);
    git::run(repo, &args)
}

/// Parses `git cat-file --batch` output into one line count per requested object (`None` when missing).
fn parse_batch_line_counts(out: &[u8], expected: usize) -> Vec<Option<u32>> {
    let mut counts = Vec::with_capacity(expected);
    let mut pos = 0;
    while counts.len() < expected && pos < out.len() {
        let Some(nl) = out[pos..].iter().position(|b| *b == b'\n') else {
            break;
        };
        let header = String::from_utf8_lossy(&out[pos..pos + nl]).into_owned();
        pos += nl + 1;
        let mut parts = header.rsplitn(2, ' ');
        let last = parts.next().unwrap_or("");
        if header.ends_with(" missing") || header.ends_with(" ambiguous") {
            counts.push(None);
            continue;
        }
        let Ok(size) = last.parse::<usize>() else {
            counts.push(None);
            continue;
        };
        let end = (pos + size).min(out.len());
        let data = &out[pos..end];
        counts.push(if is_binary(data) { None } else { Some(count_lines(data)) });
        pos = end + 1;
    }
    counts.resize(expected, None);
    counts
}

/// Sets `old_line_count` for every file that exists on the old side, reading all blobs in one `git cat-file --batch`.
fn fill_old_line_counts(repo: &Path, plan: &DiffPlan, files: &mut [DiffFileSummary]) -> Result<()> {
    let rev = match &plan.old {
        Source::Commit(sha) => sha.clone(),
        Source::Index => String::new(),
        _ => return Ok(()),
    };
    let targets: Vec<usize> = files
        .iter()
        .enumerate()
        .filter(|(_, f)| !f.binary && !matches!(f.status, FileStatus::Added | FileStatus::Untracked))
        .map(|(i, _)| i)
        .collect();
    if targets.is_empty() {
        return Ok(());
    }
    let mut input = String::new();
    for i in &targets {
        let f = &files[*i];
        input.push_str(&format!("{rev}:{}\n", f.old_path.as_deref().unwrap_or(&f.path)));
    }
    let out = git::run_with_stdin_bytes(repo, &["cat-file", "--batch"], input.as_bytes())?;
    let counts = parse_batch_line_counts(&out, targets.len());
    for (i, count) in targets.into_iter().zip(counts) {
        files[i].old_line_count = count;
    }
    Ok(())
}

fn read_source(repo: &Path, source: &Source, path: &str) -> Result<Option<Vec<u8>>> {
    match source {
        Source::EmptyTree => Ok(None),
        Source::Commit(sha) => git::show_file(repo, sha, path),
        Source::Index => git::show_file(repo, "", path),
        Source::WorkTree => {
            let full = match resolve_in_repo(repo, path) {
                Ok(p) => p,
                Err(e) if e.code == "not_found" => return Ok(None),
                Err(e) => return Err(e),
            };
            if !full.is_file() {
                return Ok(None);
            }
            Ok(Some(std::fs::read(full)?))
        }
    }
}

fn to_text(data: Option<Vec<u8>>) -> Option<String> {
    let data = data?;
    if is_binary(&data) {
        return None;
    }
    Some(String::from_utf8_lossy(&data).into_owned())
}

/// Full old/new contents of one file for hunk expansion. `None` for a side where the file does not exist (or is binary).
pub fn get_file_versions(repo: &Path, r: &str, path: &str, old_path: Option<&str>) -> Result<FileVersions> {
    let plan = plan(repo, r)?;
    let old = read_source(repo, &plan.old, old_path.unwrap_or(path))?;
    let new = read_source(repo, &plan.new, path)?;
    Ok(FileVersions {
        old_contents: to_text(old),
        new_contents: to_text(new),
    })
}

fn to_binary_side(data: Option<Vec<u8>>, with_data: bool) -> Option<BinarySide> {
    let data = data?;
    let size = data.len() as u64;
    let base64 = (with_data && size <= MAX_BASE64_BYTES).then(|| base64::engine::general_purpose::STANDARD.encode(&data));
    Some(BinarySide { size, base64 })
}

/// Size of each side of a binary file, with the bytes as base64 when `with_data` is set (image previews).
pub fn get_binary_versions(repo: &Path, r: &str, path: &str, old_path: Option<&str>, with_data: bool) -> Result<BinaryVersions> {
    let plan = plan(repo, r)?;
    let old = read_source(repo, &plan.old, old_path.unwrap_or(path))?;
    let new = read_source(repo, &plan.new, path)?;
    Ok(BinaryVersions {
        old: to_binary_side(old, with_data),
        new: to_binary_side(new, with_data),
    })
}

/// Number of lines of `path` on `side` for this ref, or `None` when the file does not exist on that side.
pub fn side_line_count(repo: &Path, r: &str, path: &str, old_path: Option<&str>, side: Side) -> Result<Option<u32>> {
    let plan = plan(repo, r)?;
    let data = match side {
        Side::Old => read_source(repo, &plan.old, old_path.unwrap_or(path))?,
        Side::New => read_source(repo, &plan.new, path)?,
    };
    Ok(data.map(|d| count_lines(&d)))
}

/// The on-disk path of `path`, which may already be gone; rejects paths that leave the repository.
fn target_path(repo: &Path, path: &str) -> Result<std::path::PathBuf> {
    resolve_in_repo(repo, path).or_else(|e| {
        if e.code == "not_found" {
            return Ok(repo.join(path));
        }
        Err(e)
    })
}

fn in_index(repo: &Path, path: &str) -> Result<bool> {
    Ok(git::run_opt(repo, &["ls-files", "--error-unmatch", "--", path])?.is_some())
}

fn remove_from_disk(full: &Path) -> Result<()> {
    if full.is_file() || full.is_symlink() {
        std::fs::remove_file(full)?;
    }
    Ok(())
}

/// Discards working-tree changes to `path`: restores it from HEAD, or deletes it when HEAD does not have it.
/// Staged changes to the file are discarded too.
pub fn revert_file(repo: &Path, path: &str) -> Result<()> {
    git::require_repo(repo)?;
    let full = target_path(repo, path)?;
    let spec = format!("HEAD:{path}");
    if git::run_opt(repo, &["cat-file", "-e", &spec])?.is_some() {
        git::run(repo, &["checkout", "HEAD", "--", path])?;
        return Ok(());
    }
    if in_index(repo, path)? {
        git::run(repo, &["rm", "--cached", "--quiet", "--", path])?;
    }
    remove_from_disk(&full)
}

/// Discards only the unstaged changes to `path`: restores it from the index, keeping staged edits, or deletes it
/// when it is untracked.
pub fn discard_unstaged_file(repo: &Path, path: &str) -> Result<()> {
    git::require_repo(repo)?;
    let full = target_path(repo, path)?;
    if in_index(repo, path)? {
        git::run(repo, &["checkout", "--", path])?;
        return Ok(());
    }
    remove_from_disk(&full)
}

/// "Revert file" for the view `r`: Unstaged restores from the index, the other working-tree views from HEAD.
pub fn revert_file_for(repo: &Path, path: &str, r: &str) -> Result<()> {
    match r.trim() {
        "unstaged" => discard_unstaged_file(repo, path),
        "staged" => Err(AppError::invalid("staged changes are unstaged, not discarded")),
        _ => revert_file(repo, path),
    }
}

fn apply_patch(repo: &Path, patch: &str, flags: &[&str]) -> Result<()> {
    git::require_repo(repo)?;
    if patch.trim().is_empty() {
        return Err(AppError::invalid("empty patch"));
    }
    let mut input = patch.to_string();
    if !input.ends_with('\n') {
        input.push('\n');
    }
    let mut args = vec!["apply"];
    args.extend_from_slice(flags);
    args.extend_from_slice(&["--unidiff-zero", "-"]);
    git::run_with_stdin(repo, &args, input.as_bytes())?;
    Ok(())
}

/// Reverse-applies a zero-context-tolerant patch to the working tree.
pub fn revert_hunk(repo: &Path, patch: &str) -> Result<()> {
    apply_patch(repo, patch, &["--reverse"])
}

/// Applies a patch to the index only (stages that part of the file).
pub fn stage_hunk(repo: &Path, patch: &str) -> Result<()> {
    apply_patch(repo, patch, &["--cached"])
}

/// Reverse-applies a patch to the index only (unstages that part of the file); the working tree is untouched.
pub fn unstage_hunk(repo: &Path, patch: &str) -> Result<()> {
    apply_patch(repo, patch, &["--cached", "--reverse"])
}

/// Paths git still knows about (on disk or in the index), so a rename's gone old side does not fail the command.
fn known_paths<'a>(repo: &Path, paths: &[&'a str]) -> Result<Vec<&'a str>> {
    let mut out = Vec::new();
    for path in paths {
        let full = target_path(repo, path)?;
        if full.symlink_metadata().is_ok() || in_index(repo, path)? {
            out.push(*path);
        }
    }
    Ok(out)
}

/// Stages every change to `paths` (`git add -A`), including deletions.
pub fn stage_file(repo: &Path, paths: &[&str]) -> Result<()> {
    git::require_repo(repo)?;
    if paths.is_empty() {
        return Err(AppError::invalid("no paths to stage"));
    }
    let paths = known_paths(repo, paths)?;
    if paths.is_empty() {
        return Err(AppError::not_found("nothing to stage"));
    }
    let mut args = vec!["add", "-A", "--"];
    args.extend(paths);
    git::run(repo, &args)?;
    Ok(())
}

/// Unstages every change to `paths`; the working tree is untouched.
pub fn unstage_file(repo: &Path, paths: &[&str]) -> Result<()> {
    git::require_repo(repo)?;
    if paths.is_empty() {
        return Err(AppError::invalid("no paths to unstage"));
    }
    for path in paths {
        target_path(repo, path)?;
    }
    let mut args = if git::head_sha(repo)?.is_some() {
        vec!["reset", "-q", "--"]
    } else {
        vec!["rm", "--cached", "-r", "-q", "--ignore-unmatch", "--"]
    };
    args.extend_from_slice(paths);
    git::run(repo, &args)?;
    Ok(())
}

/// Files bigger than this get no "viewed" snapshot (the since-viewed diff is then unavailable).
pub const VIEWED_SNAPSHOT_MAX_BYTES: usize = 1024 * 1024;

fn write_blob(repo: &Path, data: &[u8]) -> Result<String> {
    Ok(git::run_with_stdin(repo, &["hash-object", "-w", "--stdin"], data)?.trim().to_string())
}

/// Stores the current new-side contents of `path` in the repo's object database and returns the blob id, so the
/// file can later be compared with what was viewed. `None` when the file is missing, binary or too large.
pub fn snapshot_blob(repo: &Path, r: &str, path: &str) -> Result<Option<String>> {
    let plan = plan(repo, r)?;
    let Some(data) = read_source(repo, &plan.new, path)? else {
        return Ok(None);
    };
    if data.len() > VIEWED_SNAPSHOT_MAX_BYTES || is_binary(&data) {
        return Ok(None);
    }
    Ok(Some(write_blob(repo, &data)?))
}

/// Unified patch of `path` from the viewed snapshot `blob` to its current new-side contents (empty when unchanged).
pub fn changes_since_blob(repo: &Path, r: &str, path: &str, blob: &str) -> Result<String> {
    if blob.is_empty() || !blob.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(AppError::invalid("invalid snapshot id"));
    }
    let spec = format!("{blob}^{{blob}}");
    if git::run_opt(repo, &["cat-file", "-e", &spec])?.is_none() {
        return Err(AppError::not_found("the viewed version of this file is no longer available"));
    }
    let plan = plan(repo, r)?;
    let data = read_source(repo, &plan.new, path)?.unwrap_or_default();
    if data.len() > VIEWED_SNAPSHOT_MAX_BYTES || is_binary(&data) {
        return Err(AppError::invalid("file is too large or binary to compare"));
    }
    let current = write_blob(repo, &data)?;
    if current == blob {
        return Ok(String::new());
    }
    let raw = git::run(
        repo,
        &["diff", "--no-color", "--no-ext-diff", "--no-textconv", "--src-prefix=a/", "--dst-prefix=b/", blob, &current],
    )?;
    Ok(relabel_blob_patch(&raw, blob, &current, path))
}

/// `git diff <blob> <blob>` names both sides by blob id; point them at `path` instead.
fn relabel_blob_patch(raw: &str, old: &str, new: &str, path: &str) -> String {
    let body_start = raw.find("\n@@ ").map(|i| i + 1).unwrap_or(raw.len());
    let header = raw[..body_start]
        .replace(&format!("a/{old}"), &format!("a/{path}"))
        .replace(&format!("b/{new}"), &format!("b/{path}"));
    format!("{header}{}", &raw[body_start..])
}
