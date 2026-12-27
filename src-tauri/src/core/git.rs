use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use crate::core::error::{AppError, Result};
use crate::core::types::{Branch, Commit, GitRef, GitRefKind, GitStatus, OverviewFile, OverviewStatus, RepoInfo, Worktree};

pub const EMPTY_TREE_SHA: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

fn base_command(repo: &Path) -> Command {
    let mut cmd = crate::host_process::command("git");
    cmd.current_dir(repo)
        .arg("-c")
        .arg("core.quotepath=off")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("LC_ALL", "C")
        .stdin(Stdio::null());
    cmd
}

fn spawn_output(mut cmd: Command) -> Result<Output> {
    cmd.output().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            return AppError::git_failed("git executable not found on PATH");
        }
        AppError::io(format!("failed to run git: {e}"))
    })
}

fn failure(args: &[&str], out: &Output) -> AppError {
    let stderr = String::from_utf8_lossy(&out.stderr);
    let cmd = args.first().copied().unwrap_or("");
    AppError::git_failed(format!("git {cmd} failed: {}", stderr.trim()))
}

/// Runs git and returns raw stdout bytes, erroring on non-zero exit.
pub fn run_bytes(repo: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let mut cmd = base_command(repo);
    cmd.args(args);
    let out = spawn_output(cmd)?;
    if !out.status.success() {
        return Err(failure(args, &out));
    }
    Ok(out.stdout)
}

/// Runs git and returns stdout (lossy UTF-8), erroring on non-zero exit.
pub fn run(repo: &Path, args: &[&str]) -> Result<String> {
    let bytes = run_bytes(repo, args)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Runs git and returns stdout trimmed of trailing whitespace.
pub fn run_trim(repo: &Path, args: &[&str]) -> Result<String> {
    Ok(run(repo, args)?.trim_end().to_string())
}

/// Runs git; returns `Some(stdout)` on success and `None` on non-zero exit.
pub fn run_opt(repo: &Path, args: &[&str]) -> Result<Option<Vec<u8>>> {
    let mut cmd = base_command(repo);
    cmd.args(args);
    let out = spawn_output(cmd)?;
    if !out.status.success() {
        return Ok(None);
    }
    Ok(Some(out.stdout))
}

/// Runs git accepting any of `ok_codes` as success.
pub fn run_with_codes(repo: &Path, args: &[&str], ok_codes: &[i32]) -> Result<Vec<u8>> {
    let mut cmd = base_command(repo);
    cmd.args(args);
    let out = spawn_output(cmd)?;
    let code = out.status.code().unwrap_or(-1);
    if !ok_codes.contains(&code) {
        return Err(failure(args, &out));
    }
    Ok(out.stdout)
}

/// Runs git feeding `input` on stdin.
pub fn run_with_stdin(repo: &Path, args: &[&str], input: &[u8]) -> Result<String> {
    let out = run_with_stdin_bytes(repo, args, input)?;
    Ok(String::from_utf8_lossy(&out).into_owned())
}

/// Runs git feeding `input` on stdin and returns raw stdout bytes.
pub fn run_with_stdin_bytes(repo: &Path, args: &[&str], input: &[u8]) -> Result<Vec<u8>> {
    let mut cmd = base_command(repo);
    cmd.args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd
        .spawn()
        .map_err(|e| AppError::io(format!("failed to run git: {e}")))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(input)?;
    }
    let out = child.wait_with_output()?;
    if !out.status.success() {
        return Err(failure(args, &out));
    }
    Ok(out.stdout)
}

pub fn read_objects(repo: &Path, specs: &[String]) -> Result<Vec<(String, Vec<u8>)>> {
    if specs.is_empty() {
        return Ok(Vec::new());
    }
    let input = specs.iter().map(|s| format!("{s}\n")).collect::<String>();
    let out = run_with_stdin_bytes(repo, &["cat-file", "--batch"], input.as_bytes())?;
    let mut found = Vec::new();
    let mut at = 0;
    for spec in specs {
        let Some(len) = out[at..].iter().position(|b| *b == b'\n') else {
            break;
        };
        let header = String::from_utf8_lossy(&out[at..at + len]).into_owned();
        at += len + 1;
        let mut fields = header.rsplit(' ');
        let Some(size) = fields.next().and_then(|s| s.parse::<usize>().ok()) else {
            continue;
        };
        let is_blob = fields.next() == Some("blob");
        let Some(data) = out.get(at..at + size) else {
            break;
        };
        if is_blob {
            found.push((spec.clone(), data.to_vec()));
        }
        at += size + 1;
    }
    Ok(found)
}

pub fn split_nul(bytes: &[u8]) -> Vec<String> {
    bytes
        .split(|b| *b == 0)
        .filter(|s| !s.is_empty())
        .map(|s| String::from_utf8_lossy(s).into_owned())
        .collect()
}

/// Returns the repository top-level for `path`, or `None` when it is not inside a git work tree.
pub fn find_repo_root(path: &Path) -> Result<Option<PathBuf>> {
    if !path.is_dir() {
        return Ok(None);
    }
    let Some(out) = run_opt(path, &["rev-parse", "--show-toplevel"])? else {
        return Ok(None);
    };
    let root = String::from_utf8_lossy(&out).trim().to_string();
    if root.is_empty() {
        return Ok(None);
    }
    Ok(Some(PathBuf::from(root)))
}

pub fn is_git_repo(path: &Path) -> bool {
    matches!(find_repo_root(path), Ok(Some(_)))
}

pub fn require_repo(path: &Path) -> Result<()> {
    if !path.is_dir() {
        return Err(AppError::not_found(format!("{} does not exist", path.display())));
    }
    if !is_git_repo(path) {
        return Err(AppError::not_a_repo(format!("{} is not a git repository", path.display())));
    }
    Ok(())
}

pub fn head_sha(repo: &Path) -> Result<Option<String>> {
    verify_commit(repo, "HEAD")
}

pub fn has_commits(repo: &Path) -> Result<bool> {
    Ok(head_sha(repo)?.is_some())
}

/// `rev-parse --verify <rev>^{commit}`; `None` if it does not resolve.
pub fn verify_commit(repo: &Path, rev: &str) -> Result<Option<String>> {
    if rev.is_empty() || rev.starts_with('-') {
        return Ok(None);
    }
    let spec = format!("{rev}^{{commit}}");
    let out = run_opt(repo, &["rev-parse", "--verify", "--quiet", &spec])?;
    Ok(out.map(|b| String::from_utf8_lossy(&b).trim().to_string()).filter(|s| !s.is_empty()))
}

pub fn merge_base(repo: &Path, a: &str, b: &str) -> Result<Option<String>> {
    let out = run_opt(repo, &["merge-base", a, b])?;
    Ok(out.map(|b| String::from_utf8_lossy(&b).trim().to_string()).filter(|s| !s.is_empty()))
}

/// Where `head` forked from `base` before it was merged into it: once a branch is merged with a merge commit, its
/// merge-base with `base` is the branch tip itself, which would make `base...head` empty. Walks `base`'s first
/// parents back to the merge that brought `head` in and takes the merge-base with the merge's first parent.
/// `None` when `head` isn't merged that way (not merged, or fast-forwarded).
pub fn merged_fork_point(repo: &Path, base: &str, head: &str) -> Result<Option<String>> {
    let range = format!("{head}..{base}");
    let Some(out) = run_opt(repo, &["rev-list", "--first-parent", "--ancestry-path", "--reverse", &range])? else {
        return Ok(None);
    };
    let Some(merge) = String::from_utf8_lossy(&out).lines().next().map(str::to_string) else {
        return Ok(None);
    };
    let Some(before) = verify_commit(repo, &format!("{merge}^1"))? else {
        return Ok(None);
    };
    if before == head {
        return Ok(None);
    }
    merge_base(repo, &before, head)
}

/// When `branch` was created (unix seconds), from the first entry of its reflog. `None` when the reflog doesn't
/// record the creation (disabled, expired, or the branch came from a fetch) or when it was checked out again from
/// the remote branch of the same name, which carries on the same work.
pub fn branch_created_at(repo: &Path, branch: &str) -> Result<Option<i64>> {
    if branch.is_empty() || branch.starts_with('-') {
        return Ok(None);
    }
    let full = format!("refs/heads/{branch}");
    let Some(out) = run_opt(repo, &["reflog", "show", "--date=unix", "--format=%gd%x09%gs", &full, "--"])? else {
        return Ok(None);
    };
    let text = String::from_utf8_lossy(&out);
    let Some((selector, subject)) = text.lines().last().and_then(|line| line.split_once('\t')) else {
        return Ok(None);
    };
    let Some(from) = subject.strip_prefix("branch: Created from ") else {
        return Ok(None);
    };
    if from.trim().ends_with(&format!("/{branch}")) {
        return Ok(None);
    }
    Ok(selector.rsplit_once("@{").and_then(|(_, rest)| rest.strip_suffix('}')).and_then(|secs| secs.parse().ok()))
}

pub fn current_branch(repo: &Path) -> Result<Option<String>> {
    let out = run_opt(repo, &["symbolic-ref", "--quiet", "--short", "HEAD"])?;
    Ok(out.map(|b| String::from_utf8_lossy(&b).trim().to_string()).filter(|s| !s.is_empty()))
}

/// The remote pull requests are opened against: the one `gh repo set-default` picked, else `upstream`
/// (a fork setup, where `origin` is your fork), else `origin`.
pub fn choose_pr_remote(remotes: &[String], gh_resolved: &str) -> Option<String> {
    let gh_default = gh_resolved.lines().find_map(|line| {
        let (key, value) = line.split_once(char::is_whitespace)?;
        let name = key.strip_prefix("remote.")?.strip_suffix(".gh-resolved")?;
        (value.trim() == "base").then_some(name)
    });
    let has = |name: &str| remotes.iter().any(|remote| remote == name);
    if let Some(name) = gh_default.filter(|name| has(name)) {
        return Some(name.to_string());
    }
    ["upstream", "origin"].into_iter().find(|name| has(name)).map(str::to_string)
}

pub fn pr_remote(repo: &Path) -> Result<Option<String>> {
    let remotes = run_opt(repo, &["remote"])?.unwrap_or_default();
    let remotes: Vec<String> = String::from_utf8_lossy(&remotes).lines().map(str::to_string).collect();
    let gh = run_opt(repo, &["config", "--get-regexp", r"^remote\..*\.gh-resolved$"])?.unwrap_or_default();
    Ok(choose_pr_remote(&remotes, &String::from_utf8_lossy(&gh)))
}

/// Every remote's URL, the PR remote (`upstream` in a fork) first, so a clone can be matched by any of them.
pub fn remote_urls(repo: &Path) -> Result<Vec<String>> {
    let names = run_opt(repo, &["remote"])?.unwrap_or_default();
    let mut names: Vec<String> = String::from_utf8_lossy(&names).lines().map(str::to_string).collect();
    if let Some(first) = pr_remote(repo)? {
        names.retain(|name| name != &first);
        names.insert(0, first);
    }
    let mut urls = Vec::new();
    for name in names {
        if let Some(url) = run_opt(repo, &["remote", "get-url", &name])? {
            let url = String::from_utf8_lossy(&url).trim().to_string();
            if !url.is_empty() {
                urls.push(url);
            }
        }
    }
    Ok(urls)
}

pub fn remote_url(repo: &Path) -> Result<Option<String>> {
    let out = run_opt(repo, &["remote", "get-url", "origin"])?;
    if let Some(url) = out.map(|b| String::from_utf8_lossy(&b).trim().to_string()).filter(|s| !s.is_empty()) {
        return Ok(Some(url));
    }
    let remotes = run_opt(repo, &["remote"])?.unwrap_or_default();
    let first = String::from_utf8_lossy(&remotes).lines().next().map(str::to_string);
    let Some(first) = first else {
        return Ok(None);
    };
    let out = run_opt(repo, &["remote", "get-url", &first])?;
    Ok(out.map(|b| String::from_utf8_lossy(&b).trim().to_string()).filter(|s| !s.is_empty()))
}

fn dir_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}

/// Inspects `path`. Git repos are reported at their top-level; plain folders are returned as-is.
pub fn repo_info(path: &Path) -> Result<RepoInfo> {
    if !path.is_dir() {
        return Err(AppError::not_found(format!("{} is not a directory", path.display())));
    }
    let Some(root) = find_repo_root(path)? else {
        let canonical = path.canonicalize()?;
        return Ok(RepoInfo {
            path: canonical.to_string_lossy().into_owned(),
            name: dir_name(&canonical),
            is_git: false,
            branch: None,
            head_sha: None,
            remote_url: None,
            pr_remote: None,
        });
    };
    Ok(RepoInfo {
        path: root.to_string_lossy().into_owned(),
        name: dir_name(&root),
        is_git: true,
        branch: current_branch(&root)?,
        head_sha: head_sha(&root)?,
        remote_url: remote_url(&root)?,
        pr_remote: pr_remote(&root)?,
    })
}

const LOG_FORMAT: &str = "--format=%x1e%H%x1f%h%x1f%s%x1f%an%x1f%ae%x1f%aI%x1f%P%x1f%D";

fn parse_decorations(raw: &str) -> Vec<GitRef> {
    let mut refs = Vec::new();
    for part in raw.split(", ").map(str::trim).filter(|p| !p.is_empty()) {
        if part == "HEAD" {
            refs.push(GitRef { kind: GitRefKind::Head, name: "HEAD".into(), current: false });
            continue;
        }
        let (current, name) = match part.strip_prefix("HEAD -> ") {
            Some(rest) => (true, rest),
            None => (false, part),
        };
        let name = name.strip_prefix("tag: ").unwrap_or(name);
        if let Some(branch) = name.strip_prefix("refs/heads/") {
            refs.push(GitRef { kind: GitRefKind::Branch, name: branch.into(), current });
            continue;
        }
        if let Some(remote) = name.strip_prefix("refs/remotes/") {
            if remote.ends_with("/HEAD") {
                continue;
            }
            refs.push(GitRef { kind: GitRefKind::Remote, name: remote.into(), current: false });
            continue;
        }
        if let Some(tag) = name.strip_prefix("refs/tags/") {
            refs.push(GitRef { kind: GitRefKind::Tag, name: tag.into(), current: false });
        }
    }
    refs
}

fn parse_shortstat(line: &str) -> (u32, u32, u32) {
    let mut stats = (0, 0, 0);
    for part in line.split(',') {
        let part = part.trim();
        let Some((n, rest)) = part.split_once(' ') else {
            continue;
        };
        let Ok(n) = n.parse::<u32>() else {
            continue;
        };
        if rest.starts_with("file") {
            stats.0 = n;
        } else if rest.starts_with("insertion") {
            stats.1 = n;
        } else if rest.starts_with("deletion") {
            stats.2 = n;
        }
    }
    stats
}

fn parse_log(out: &str) -> Vec<Commit> {
    out.split('\x1e')
        .map(|r| r.trim_matches(|c| c == '\n' || c == '\r'))
        .filter(|r| !r.is_empty())
        .filter_map(|r| {
            let (header, stat) = r.split_once('\n').unwrap_or((r, ""));
            let mut parts = header.split('\x1f');
            let (files_changed, additions, deletions) = parse_shortstat(stat.trim());
            Some(Commit {
                sha: parts.next()?.to_string(),
                short_sha: parts.next()?.to_string(),
                subject: parts.next()?.to_string(),
                author: parts.next()?.to_string(),
                author_email: parts.next()?.to_string(),
                date: parts.next()?.to_string(),
                parents: parts.next().unwrap_or("").split_whitespace().map(str::to_string).collect(),
                files_changed,
                additions,
                deletions,
                refs: parse_decorations(parts.next().unwrap_or("")),
            })
        })
        .collect()
}

fn log_query(repo: &Path, limit: u32, filter: Option<String>, all: bool, path: Option<&str>) -> Result<Vec<Commit>> {
    let n = format!("-n{limit}");
    let mut args = vec!["log", "--decorate=full", LOG_FORMAT, "--shortstat", &n];
    let filter_arg;
    if let Some(f) = filter {
        filter_arg = f;
        args.push(&filter_arg);
        args.push("-i");
        args.push("--fixed-strings");
    }
    if all || path.is_some() {
        args.extend(history_revs(all));
        args.push("--");
    }
    if let Some(path) = path {
        args.push(path);
    }
    let Some(out) = run_opt(repo, &args)? else {
        return Ok(Vec::new());
    };
    Ok(parse_log(&String::from_utf8_lossy(&out)))
}

/// Commits on HEAD that are not on `base` (`base..HEAD`), like a pull request's commit list. Empty when `base` does not resolve.
pub fn list_branch_commits(repo: &Path, base: &str, count: u32, skip: u32) -> Result<Vec<Commit>> {
    require_repo(repo)?;
    if !has_commits(repo)? {
        return Ok(Vec::new());
    }
    let Some(base_sha) = verify_commit(repo, base)? else {
        return Ok(Vec::new());
    };
    let n = format!("-n{count}");
    let s = format!("--skip={skip}");
    let range = format!("{base_sha}..HEAD");
    let out = run(repo, &["log", "--decorate=full", LOG_FORMAT, "--shortstat", &n, &s, &range])?;
    Ok(parse_log(&out))
}

fn history_revs(all: bool) -> Vec<&'static str> {
    if all {
        return vec!["--branches", "--remotes", "--tags", "HEAD"];
    }
    vec!["HEAD"]
}

pub fn list_history(repo: &Path, all: bool, count: u32, skip: u32, search: Option<&str>, path: Option<&str>) -> Result<Vec<Commit>> {
    require_repo(repo)?;
    if !has_commits(repo)? {
        return Ok(Vec::new());
    }
    let path = path.map(str::trim).filter(|p| !p.is_empty());
    if let Some(search) = search.map(str::trim).filter(|s| !s.is_empty()) {
        return search_commits(repo, all, !all, count, skip, search, path);
    }
    let n = format!("-n{count}");
    let s = format!("--skip={skip}");
    let mut args = vec!["log", "--decorate=full", LOG_FORMAT, "--shortstat", "--date-order", &n, &s];
    if let Some(path) = path {
        if is_file_at_head(repo, path)? {
            args.push("--follow");
        }
    }
    args.extend(history_revs(all));
    args.push("--");
    if let Some(path) = path {
        args.push(path);
    }
    let out = run(repo, &args)?;
    Ok(parse_log(&out))
}

pub fn history_tips(repo: &Path, all: bool) -> Result<String> {
    use std::hash::{Hash, Hasher};
    let head = run_opt(repo, &["rev-parse", "HEAD"])?.unwrap_or_default();
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    head.hash(&mut hasher);
    if all {
        run(repo, &["for-each-ref", "--format=%(objectname) %(refname)", "refs/heads", "refs/remotes", "refs/tags"])?.hash(&mut hasher);
    }
    Ok(format!("{:016x}", hasher.finish()))
}

fn is_file_at_head(repo: &Path, path: &str) -> Result<bool> {
    let spec = format!("HEAD:{path}");
    Ok(run_opt(repo, &["cat-file", "-t", &spec])?.is_some_and(|out| out.starts_with(b"blob")))
}

pub fn refs_containing(repo: &Path, sha: &str) -> Result<Vec<GitRef>> {
    let current = run_opt(repo, &["symbolic-ref", "-q", "HEAD"])?.map(|out| String::from_utf8_lossy(&out).trim().to_string());
    let contains = format!("--contains={sha}");
    let out = run(repo, &["for-each-ref", &contains, "--format=%(refname)", "refs/heads", "refs/remotes", "refs/tags"])?;
    let mut refs = Vec::new();
    for line in out.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if let Some(branch) = line.strip_prefix("refs/heads/") {
            refs.push(GitRef { kind: GitRefKind::Branch, name: branch.into(), current: current.as_deref() == Some(line) });
            continue;
        }
        if let Some(remote) = line.strip_prefix("refs/remotes/") {
            if !remote.ends_with("/HEAD") {
                refs.push(GitRef { kind: GitRefKind::Remote, name: remote.into(), current: false });
            }
            continue;
        }
        if let Some(tag) = line.strip_prefix("refs/tags/") {
            refs.push(GitRef { kind: GitRefKind::Tag, name: tag.into(), current: false });
        }
    }
    Ok(refs)
}

pub fn commit_message(repo: &Path, sha: &str) -> Result<(String, String, String, String)> {
    let out = run(repo, &["show", "-s", "--format=%B%x1f%cn%x1f%ce%x1f%cI", sha, "--"])?;
    let mut parts = out.splitn(4, '\x1f');
    let message = parts.next().unwrap_or("").trim_end().to_string();
    let committer = parts.next().unwrap_or("").to_string();
    let committer_email = parts.next().unwrap_or("").to_string();
    let committer_date = parts.next().unwrap_or("").trim().to_string();
    Ok((message, committer, committer_email, committer_date))
}

/// Lists commits reachable from HEAD. `search` matches the message (case-insensitive) or the author.
pub fn list_commits(repo: &Path, count: u32, skip: u32, search: Option<&str>) -> Result<Vec<Commit>> {
    require_repo(repo)?;
    if !has_commits(repo)? {
        return Ok(Vec::new());
    }
    let search = search.map(str::trim).filter(|s| !s.is_empty());
    let Some(search) = search else {
        let n = format!("-n{count}");
        let s = format!("--skip={skip}");
        let out = run(repo, &["log", "--decorate=full", LOG_FORMAT, "--shortstat", &n, &s])?;
        return Ok(parse_log(&out));
    };
    search_commits(repo, false, false, count, skip, search, None)
}

pub fn search_commits(repo: &Path, all: bool, on_head: bool, count: u32, skip: u32, search: &str, path: Option<&str>) -> Result<Vec<Commit>> {
    let limit = count.saturating_add(skip);
    let mut merged = log_query(repo, limit, Some(format!("--grep={search}")), all, path)?;
    merged.extend(log_query(repo, limit, Some(format!("--author={search}")), all, path)?);
    let lower = search.to_lowercase();
    if path.is_none() && lower.len() >= 4 && lower.chars().all(|c| c.is_ascii_hexdigit()) {
        if let Some(sha) = verify_commit(repo, &lower)? {
            let reachable = !on_head || run_opt(repo, &["merge-base", "--is-ancestor", &sha, "HEAD"])?.is_some();
            if reachable {
                let out = run(repo, &["log", "--decorate=full", LOG_FORMAT, "--shortstat", "-n1", &sha])?;
                merged.extend(parse_log(&out));
            }
        }
    }
    merged.sort_by(|a, b| b.date.cmp(&a.date));
    let mut seen = std::collections::HashSet::new();
    merged.retain(|c| seen.insert(c.sha.clone()));
    Ok(merged
        .into_iter()
        .skip(skip as usize)
        .take(count as usize)
        .collect())
}

fn parse_track(track: &str) -> (u32, u32) {
    let mut ahead = 0;
    let mut behind = 0;
    for part in track.split(',') {
        let part = part.trim();
        if let Some(n) = part.strip_prefix("ahead ") {
            ahead = n.trim().parse().unwrap_or(0);
        } else if let Some(n) = part.strip_prefix("behind ") {
            behind = n.trim().parse().unwrap_or(0);
        }
    }
    (ahead, behind)
}

pub fn list_branches(repo: &Path) -> Result<Vec<Branch>> {
    require_repo(repo)?;
    let out = run(
        repo,
        &[
            "for-each-ref",
            "--format=%(refname)%1f%(refname:short)%1f%(HEAD)%1f%(upstream:short)%1f%(upstream:track,nobracket)%1f%(symref)",
            "--sort=-committerdate",
            "refs/heads",
            "refs/remotes",
        ],
    )?;
    let mut branches = Vec::new();
    for line in out.lines() {
        let parts: Vec<&str> = line.split('\x1f').collect();
        if parts.len() < 6 {
            continue;
        }
        let (full, short, head, upstream, track, symref) =
            (parts[0], parts[1], parts[2], parts[3], parts[4], parts[5]);
        if !symref.is_empty() {
            continue;
        }
        let is_remote = full.starts_with("refs/remotes/");
        let (ahead, behind) = parse_track(track);
        branches.push(Branch {
            name: short.to_string(),
            is_remote,
            is_current: head == "*",
            upstream: (!upstream.is_empty()).then(|| upstream.to_string()),
            ahead,
            behind,
        });
    }
    branches.sort_by_key(|b| (!b.is_current, b.is_remote));
    Ok(branches)
}

/// The local branch HEAD was built on top of `trunk` (the nearest branch tip among HEAD's own commits), so a branch
/// in a stack compares against the one below it. `None` when HEAD sits straight on `trunk`.
pub fn parent_branch(repo: &Path, trunk: &str) -> Result<Option<String>> {
    require_repo(repo)?;
    let (Some(head), Some(_)) = (head_sha(repo)?, verify_commit(repo, trunk)?) else {
        return Ok(None);
    };
    let range = format!("{trunk}..{head}");
    let Some(out) = run_opt(repo, &["rev-list", "--topo-order", "--max-count=2000", &range])? else {
        return Ok(None);
    };
    let order: HashMap<String, usize> = String::from_utf8_lossy(&out)
        .lines()
        .enumerate()
        .map(|(index, sha)| (sha.to_string(), index))
        .collect();
    let current = current_branch(repo)?;
    let tips = run(repo, &["for-each-ref", "--format=%(refname:short)%1f%(objectname)", "refs/heads"])?;
    let mut best: Option<(usize, String)> = None;
    for line in tips.lines() {
        let Some((name, sha)) = line.split_once('\x1f') else {
            continue;
        };
        if sha == head || current.as_deref() == Some(name) {
            continue;
        }
        let Some(&index) = order.get(sha) else {
            continue;
        };
        if best.as_ref().is_none_or(|(nearest, _)| index < *nearest) {
            best = Some((index, name.to_string()));
        }
    }
    Ok(best.map(|(_, name)| name))
}

/// Working trees that share `repo`'s repository, the main one first. Bare, prunable and missing ones are left out.
pub fn list_worktrees(repo: &Path) -> Result<Vec<Worktree>> {
    require_repo(repo)?;
    let out = run(repo, &["worktree", "list", "--porcelain"])?;
    let current = run_trim(repo, &["rev-parse", "--show-toplevel"])
        .ok()
        .and_then(|top| PathBuf::from(top).canonicalize().ok());
    Ok(parse_worktrees(&out, current.as_deref()))
}

fn parse_worktrees(out: &str, current: Option<&Path>) -> Vec<Worktree> {
    let mut worktrees = Vec::new();
    for (index, block) in out.split("\n\n").filter(|block| !block.trim().is_empty()).enumerate() {
        let mut path = None;
        let mut head = None;
        let mut branch = None;
        let mut skip = false;
        for line in block.lines() {
            let (key, value) = line.split_once(' ').unwrap_or((line, ""));
            match key {
                "worktree" => path = Some(value.to_string()),
                "HEAD" => head = Some(value.get(..7).unwrap_or(value).to_string()),
                "branch" => branch = Some(value.strip_prefix("refs/heads/").unwrap_or(value).to_string()),
                "bare" | "prunable" => skip = true,
                _ => {}
            }
        }
        let Some(path) = path else {
            continue;
        };
        if skip || !Path::new(&path).is_dir() {
            continue;
        }
        let is_current = current.is_some_and(|current| Path::new(&path).canonicalize().is_ok_and(|p| p == current));
        worktrees.push(Worktree { path, branch, head, is_main: index == 0, is_current });
    }
    worktrees
}

pub fn status(repo: &Path) -> Result<GitStatus> {
    require_repo(repo)?;
    let out = run_bytes(
        repo,
        &["status", "--porcelain=v2", "--branch", "-z", "--untracked-files=all"],
    )?;
    let records = split_nul(&out);
    let mut st = GitStatus {
        branch: None,
        upstream: None,
        ahead: 0,
        behind: 0,
        staged: 0,
        unstaged: 0,
        untracked: 0,
        dirty: false,
    };
    let mut i = 0;
    while i < records.len() {
        let rec = &records[i];
        i += 1;
        if let Some(header) = rec.strip_prefix("# ") {
            if let Some(head) = header.strip_prefix("branch.head ") {
                if head != "(detached)" {
                    st.branch = Some(head.to_string());
                }
            } else if let Some(up) = header.strip_prefix("branch.upstream ") {
                st.upstream = Some(up.to_string());
            } else if let Some(ab) = header.strip_prefix("branch.ab ") {
                for part in ab.split_whitespace() {
                    if let Some(n) = part.strip_prefix('+') {
                        st.ahead = n.parse().unwrap_or(0);
                    } else if let Some(n) = part.strip_prefix('-') {
                        st.behind = n.parse().unwrap_or(0);
                    }
                }
            }
            continue;
        }
        let kind = rec.chars().next().unwrap_or(' ');
        match kind {
            '1' | '2' => {
                let xy: Vec<char> = rec.chars().skip(2).take(2).collect();
                if xy.first().is_some_and(|c| *c != '.') {
                    st.staged += 1;
                }
                if xy.get(1).is_some_and(|c| *c != '.') {
                    st.unstaged += 1;
                }
                if kind == '2' {
                    i += 1;
                }
            }
            'u' => st.unstaged += 1,
            '?' => st.untracked += 1,
            _ => {}
        }
    }
    st.dirty = st.staged + st.unstaged + st.untracked > 0;
    Ok(st)
}

/// Untracked, not-ignored files relative to the repo root.
pub fn untracked_files(repo: &Path) -> Result<Vec<String>> {
    let out = run_bytes(repo, &["ls-files", "-z", "--others", "--exclude-standard"])?;
    Ok(split_nul(&out))
}

/// `git show <rev>:<path>`; `None` when the path does not exist at that revision.
pub fn show_file(repo: &Path, rev: &str, path: &str) -> Result<Option<Vec<u8>>> {
    let spec = format!("{rev}:{path}");
    run_opt(repo, &["show", "--no-textconv", &spec])
}

/// Uncommitted files for the repo dashboard. A file both staged and modified is reported as `modified`,
/// untracked files as `added` (same precedence as the old web app).
pub fn overview(repo: &Path) -> Result<Vec<OverviewFile>> {
    require_repo(repo)?;
    let mut files: Vec<OverviewFile> = Vec::new();
    let mut set = |path: String, status: OverviewStatus| {
        if let Some(existing) = files.iter_mut().find(|f| f.path == path) {
            existing.status = status;
            return;
        }
        files.push(OverviewFile { path, status });
    };
    if has_commits(repo)? {
        for path in split_nul(&run_bytes(repo, &["diff", "--cached", "--name-only", "-z"])?) {
            set(path, OverviewStatus::Staged);
        }
    } else {
        for path in split_nul(&run_bytes(repo, &["ls-files", "-z", "--cached"])?) {
            set(path, OverviewStatus::Staged);
        }
    }
    for path in split_nul(&run_bytes(repo, &["diff", "--name-only", "-z"])?) {
        set(path, OverviewStatus::Modified);
    }
    for path in untracked_files(repo)? {
        if path.ends_with('/') {
            continue;
        }
        set(path, OverviewStatus::Added);
    }
    Ok(files)
}
