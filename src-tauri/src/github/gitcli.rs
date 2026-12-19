use std::process::Stdio;

use crate::core::{AppError, Result};

pub struct GitOutput {
    pub ok: bool,
    pub output: String,
}

pub async fn run(repo: &str, args: &[&str]) -> Result<GitOutput> {
    let out = crate::host_process::tokio_command("git")
        .args(["-c", "core.quotepath=off"])
        .args(args)
        .current_dir(repo)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_ASKPASS", "")
        .env("GCM_INTERACTIVE", "never")
        .stdin(Stdio::null())
        .output()
        .await
        .map_err(|e| AppError::new("git", format!("failed to run git: {e}")))?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    let output = match (stdout.trim().is_empty(), stderr.trim().is_empty()) {
        (false, false) => format!("{}\n{}", stdout.trim_end(), stderr.trim_end()),
        (false, true) => stdout.trim_end().to_string(),
        _ => stderr.trim_end().to_string(),
    };
    Ok(GitOutput {
        ok: out.status.success(),
        output,
    })
}

/// Stages exactly `paths` (new, changed or deleted) and commits only them; anything else already staged stays staged.
pub async fn commit_paths(repo: &str, message: &str, paths: &[String]) -> Result<GitOutput> {
    if paths.is_empty() {
        return Err(AppError::invalid("pick at least one file to commit"));
    }
    let mut add: Vec<&str> = vec!["--literal-pathspecs", "add", "-A", "--"];
    add.extend(paths.iter().map(String::as_str));
    let added = run(repo, &add).await?;
    if !added.ok {
        return Ok(added);
    }
    let mut commit: Vec<&str> = vec!["--literal-pathspecs", "commit", "-m", message, "--"];
    commit.extend(paths.iter().map(String::as_str));
    run(repo, &commit).await
}

pub async fn run_ok(repo: &str, args: &[&str]) -> Result<String> {
    let out = run(repo, args).await?;
    if !out.ok {
        return Err(AppError::new("git", out.output));
    }
    Ok(out.output)
}

pub async fn current_branch(repo: &str) -> Result<Option<String>> {
    let out = run(repo, &["symbolic-ref", "--quiet", "--short", "HEAD"]).await?;
    if !out.ok || out.output.is_empty() {
        return Ok(None);
    }
    Ok(Some(out.output))
}

pub async fn head_sha(repo: &str) -> Result<String> {
    run_ok(repo, &["rev-parse", "HEAD"]).await
}

pub async fn is_dirty(repo: &str) -> Result<bool> {
    let out = run_ok(repo, &["status", "--porcelain", "--untracked-files=no"]).await?;
    Ok(!out.trim().is_empty())
}

/// Paths whose working-tree (or index) content differs from HEAD, including untracked files.
pub async fn changed_files(repo: &str) -> Result<std::collections::HashSet<String>> {
    let tracked = run_ok(repo, &["diff", "HEAD", "--name-only", "--no-renames"]).await?;
    let untracked = run_ok(repo, &["ls-files", "--others", "--exclude-standard"]).await?;
    Ok(tracked
        .lines()
        .chain(untracked.lines())
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect())
}

pub async fn ensure_clean(repo: &str, action: &str) -> Result<()> {
    if is_dirty(repo).await? {
        return Err(AppError::new(
            "dirty",
            format!("Working tree has uncommitted changes. Commit or stash them before {action}."),
        ));
    }
    Ok(())
}

pub async fn has_upstream(repo: &str) -> Result<bool> {
    let out = run(repo, &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"]).await?;
    Ok(out.ok)
}

/// The name and URL of the remote pull requests live on (`upstream` in a fork setup, usually `origin`).
pub async fn pr_remote(repo: &str) -> Result<(String, String)> {
    let remotes = run(repo, &["remote"]).await?;
    let remotes: Vec<String> = if remotes.ok { remotes.output.lines().map(str::to_string).collect() } else { Vec::new() };
    let gh = run(repo, &["config", "--get-regexp", r"^remote\..*\.(gh|glab)-resolved$"]).await?;
    let gh = if gh.ok { gh.output } else { String::new() };
    let Some(name) = crate::core::git::choose_pr_remote(&remotes, &gh) else {
        return Err(AppError::new(
            "not_github",
            "This repository has no `origin` or `upstream` remote. Add a GitHub or GitLab remote to use pull requests.",
        ));
    };
    let url = run_ok(repo, &["remote", "get-url", &name]).await?;
    Ok((name, url))
}

/// The name of a remote pointing at `slug`, if any (e.g. your fork's `origin` in a fork setup).
pub async fn remote_for(repo: &str, slug: &crate::github::remote::RepoSlug) -> Result<Option<String>> {
    let out = run(repo, &["remote", "-v"]).await?;
    if !out.ok {
        return Ok(None);
    }
    Ok(out.output.lines().find_map(|line| {
        let mut parts = line.split_whitespace();
        let name = parts.next()?;
        let url = parts.next()?;
        crate::github::remote::any_slug(url).filter(|found| found.matches(slug)).map(|_| name.to_string())
    }))
}

pub async fn branch_exists(repo: &str, branch: &str) -> Result<bool> {
    let refname = format!("refs/heads/{branch}");
    Ok(run(repo, &["show-ref", "--verify", "--quiet", &refname]).await?.ok)
}

/// The remote and ref local `branch` tracks (`branch.<name>.remote` / `.merge`), `None` without an upstream.
pub async fn upstream_of(repo: &str, branch: &str) -> Result<Option<(String, String)>> {
    let remote = run(repo, &["config", "--get", &format!("branch.{branch}.remote")]).await?;
    let merge = run(repo, &["config", "--get", &format!("branch.{branch}.merge")]).await?;
    if !remote.ok || !merge.ok {
        return Ok(None);
    }
    Ok(Some((remote.output.trim().to_string(), merge.output.trim().to_string())))
}

/// `git merge-base --is-ancestor ancestor descendant`.
pub async fn is_ancestor(repo: &str, ancestor: &str, descendant: &str) -> Result<bool> {
    Ok(run(repo, &["merge-base", "--is-ancestor", ancestor, descendant]).await?.ok)
}

async fn stash_top(repo: &str) -> Result<Option<String>> {
    let out = run(repo, &["rev-parse", "--verify", "--quiet", "refs/stash"]).await?;
    Ok(out.ok.then(|| out.output.trim().to_string()).filter(|sha| !sha.is_empty()))
}

/// `git stash push --include-untracked -m <message>`; returns the new stash commit, `None` when there was nothing to stash.
pub async fn stash_push(repo: &str, message: &str) -> Result<Option<String>> {
    let before = stash_top(repo).await?;
    run_ok(repo, &["stash", "push", "--include-untracked", "-m", message]).await?;
    let after = stash_top(repo).await?;
    if after.is_none() || after == before {
        return Ok(None);
    }
    Ok(after)
}

/// Pops the stash entry whose commit is `sha` (restoring the index when possible).
pub async fn stash_restore(repo: &str, sha: &str) -> Result<()> {
    let list = run_ok(repo, &["stash", "list", "--format=%H"]).await?;
    let index = list.lines().position(|line| line.trim() == sha).ok_or_else(|| {
        AppError::not_found("That stash no longer exists. It may have been restored or dropped already.")
    })?;
    let entry = format!("stash@{{{index}}}");
    if run(repo, &["stash", "pop", "--index", &entry]).await?.ok {
        return Ok(());
    }
    if is_dirty(repo).await? {
        return Err(AppError::new(
            "stash_conflict",
            format!("Could not restore {entry} cleanly. Resolve the conflicts, then run `git stash drop {entry}`."),
        ));
    }
    run_ok(repo, &["stash", "pop", &entry]).await?;
    Ok(())
}

fn holds_only_tracked(target: &std::path::Path, folder: &str, tracked: &std::collections::HashSet<&str>) -> bool {
    let Ok(entries) = std::fs::read_dir(target.join(folder)) else {
        return false;
    };
    let mut any = false;
    for entry in entries {
        let Ok(entry) = entry else {
            return false;
        };
        let path = format!("{folder}/{}", entry.file_name().to_string_lossy());
        let is_dir = entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false);
        let kept = if is_dir { holds_only_tracked(target, &path, tracked) } else { tracked.contains(path.as_str()) };
        if !kept {
            return false;
        }
        any = true;
    }
    any
}

fn untracked_obstruction(target: &std::path::Path, tracked: &std::collections::HashSet<&str>, path: &str) -> bool {
    if !tracked.contains(path) {
        if let Ok(meta) = target.join(path).symlink_metadata() {
            if !meta.is_dir() || !holds_only_tracked(target, path, tracked) {
                return true;
            }
        }
    }
    let mut prefix = String::new();
    for part in path.split('/').collect::<Vec<_>>().split_last().map(|(_, dirs)| dirs.to_vec()).unwrap_or_default() {
        if !prefix.is_empty() {
            prefix.push('/');
        }
        prefix.push_str(part);
        let meta = target.join(&prefix).symlink_metadata();
        if meta.map(|m| !m.is_dir()).unwrap_or(false) && !tracked.contains(prefix.as_str()) {
            return true;
        }
    }
    false
}

/// Files that moving `branch` with its changes from the worktree at `from` to `to` would write, but that `to` already
/// has outside git (untracked or ignored, like `.env`, or a file where a folder must go): they would clash or be lost.
pub async fn move_collisions(from: &str, to: &str, branch: &str) -> Result<Vec<String>> {
    let reference = format!("refs/heads/{branch}");
    let incoming = [
        run_ok(from, &["ls-tree", "-r", "--name-only", "-z", &reference]).await?,
        run_ok(from, &["diff", "--cached", "--no-renames", "--name-only", "--diff-filter=A", "-z"]).await?,
        run_ok(from, &["ls-files", "--others", "--exclude-standard", "-z"]).await?,
    ];
    let tracked = run_ok(to, &["ls-files", "-z"]).await?;
    let tracked: std::collections::HashSet<&str> = tracked.split('\0').filter(|p| !p.is_empty()).collect();
    let target = std::path::Path::new(to);
    let mut hits: Vec<String> = incoming
        .iter()
        .flat_map(|list| list.split('\0'))
        .filter(|p| !p.is_empty() && untracked_obstruction(target, &tracked, p))
        .map(str::to_string)
        .collect();
    hits.sort();
    hits.dedup();
    Ok(hits)
}

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BranchMove {
    /// Uncommitted changes were brought along.
    pub carried: bool,
    /// The changes stayed in this stash entry, because applying them here failed (the reason).
    pub unapplied: Option<String>,
}

async fn on_branch(repo: &str, branch: &str) -> bool {
    let Ok(out) = run(repo, &["symbolic-ref", "--quiet", "HEAD"]).await else {
        return false;
    };
    out.ok && out.output.trim() == format!("refs/heads/{branch}")
}

async fn has_uncommitted(repo: &str) -> Result<bool> {
    Ok(!run_ok(repo, &["status", "--porcelain", "--untracked-files=all", "--ignore-submodules=none"]).await?.trim().is_empty())
}

async fn operation_in_progress(repo: &str) -> Result<bool> {
    for head in ["MERGE_HEAD", "CHERRY_PICK_HEAD", "REVERT_HEAD", "REBASE_HEAD"] {
        if run(repo, &["rev-parse", "--quiet", "--verify", head]).await?.ok {
            return Ok(true);
        }
    }
    let dirs = run_ok(repo, &["rev-parse", "--git-path", "rebase-merge", "--git-path", "rebase-apply"]).await?;
    Ok(dirs.lines().any(|dir| std::path::Path::new(repo).join(dir.trim()).exists()))
}

/// The stash entry whose message is `label` (unique per move), so a stash another worktree pushed meanwhile isn't taken.
async fn own_stash(repo: &str, label: &str) -> Option<String> {
    let out = run(repo, &["log", "-g", "--format=%H%x00%gs", "refs/stash"]).await.ok()?;
    if !out.ok {
        return None;
    }
    out.output
        .lines()
        .filter_map(|line| line.split_once('\0'))
        .find(|(_, subject)| subject.ends_with(label))
        .map(|(sha, _)| sha.to_string())
}

/// Puts `branch` back in `from` and restores `stash` there, after a failed move; says where things are if it can't.
async fn put_back(from: &str, branch: &str, stash: Option<&str>, label: &str, reason: String) -> AppError {
    let reattached = run(from, &["checkout", branch, "--"]).await.map(|out| out.ok).unwrap_or(false) && on_branch(from, branch).await;
    let Some(sha) = stash else {
        if reattached {
            return AppError::new("git", format!("Nothing changed. {reason}"));
        }
        return AppError::new("detached", format!("{from} has no branch checked out; run git switch {branch} there. {reason}"));
    };
    if !reattached {
        return AppError::new(
            "stash_kept",
            format!("Your changes are safe in git stash as “{label}”. {from} has no branch checked out: run git switch {branch} there, then apply the stash. {reason}"),
        );
    }
    match stash_restore(from, sha).await {
        Ok(()) => AppError::new("git", format!("Nothing changed. {reason}")),
        Err(error) => AppError::new(
            "stash_kept",
            format!("Your changes are safe in git stash as “{label}”; apply it in {from}. {}", error.message),
        ),
    }
}

/// Moves local `branch` from the worktree at `from` to the one at `to`, as it is: nothing is fetched or reset. With
/// `carry`, its uncommitted changes (untracked files included) come along, applied at the same commit so they can't
/// conflict. Refuses when `to` has tracked changes or files the move would overwrite, or when `from` moved on.
pub async fn move_branch(from: &str, to: &str, branch: &str, carry: bool, label: &str) -> Result<BranchMove> {
    if branch.is_empty() || branch.starts_with('-') {
        return Err(AppError::invalid("invalid branch name"));
    }
    let reference = format!("refs/heads/{branch}");
    let sha = run_ok(from, &["rev-parse", "--verify", &format!("{reference}^{{commit}}")]).await?;
    if !on_branch(from, branch).await {
        return Err(AppError::new("changed", format!("{from} is no longer on {branch}. Nothing was moved.")));
    }
    ensure_clean(to, "moving a branch here").await?;
    if operation_in_progress(from).await? {
        return Err(AppError::new("changed", format!("{from} is in the middle of a merge, rebase or cherry-pick. Finish or abort it first.")));
    }
    let dirty = has_uncommitted(from).await?;
    if dirty && !carry {
        return Err(AppError::new("changed", format!("{from} has new uncommitted changes. Nothing was moved.")));
    }
    let clashes = move_collisions(from, to, branch).await?;
    if !clashes.is_empty() {
        let shown: Vec<&str> = clashes.iter().take(3).map(String::as_str).collect();
        let more = if clashes.len() > 3 { "…" } else { "" };
        return Err(AppError::new(
            "collisions",
            format!("Nothing was moved: {}{more} already exist here outside git (ignored files like .env count). Move or rename them first.", shown.join(", ")),
        ));
    }
    let mut stash = None;
    if dirty {
        let before = stash_top(from).await?;
        let pushed = run_ok(from, &["stash", "push", "--include-untracked", "-m", label]).await;
        stash = own_stash(from, label).await.filter(|sha| Some(sha) != before.as_ref());
        if let Err(error) = pushed {
            if stash.is_some() {
                return Err(put_back(from, branch, stash.as_deref(), label, error.message).await);
            }
            return Err(AppError::new("git", format!("Could not stash the changes. Nothing was moved. {}", error.message)));
        }
        if stash.is_none() || has_uncommitted(from).await? {
            return Err(put_back(from, branch, stash.as_deref(), label, "Some changes could not be stashed (a submodule?), so nothing was moved.".into()).await);
        }
    }
    if let Err(error) = run_ok(from, &["checkout", "--detach", sha.trim()]).await {
        return Err(put_back(from, branch, stash.as_deref(), label, error.message).await);
    }
    if let Err(error) = run_ok(to, &["checkout", "--no-overwrite-ignore", branch, "--"]).await {
        if !on_branch(to, branch).await {
            return Err(put_back(from, branch, stash.as_deref(), label, error.message).await);
        }
    }
    let Some(sha) = stash else {
        return Ok(BranchMove { carried: false, unapplied: None });
    };
    let unapplied = stash_restore(to, &sha).await.err().map(|error| error.message);
    Ok(BranchMove { carried: true, unapplied })
}

/// Switches to a local branch or commit; refuses when tracked files have uncommitted changes.
pub async fn checkout(repo: &str, target: &str) -> Result<()> {
    let target = target.trim();
    if target.is_empty() || target.starts_with('-') {
        return Err(AppError::invalid("invalid branch name"));
    }
    ensure_clean(repo, "switching branches").await?;
    run_ok(repo, &["checkout", "--no-overwrite-ignore", target, "--"]).await?;
    Ok(())
}

/// `https://github.com/o/r`, `git@github.com:o/r.git` or `o/r` → a clone URL and the folder name it creates.
pub fn clone_target(input: &str) -> Result<(String, String)> {
    let input = input.trim().trim_end_matches('/');
    if input.is_empty() || input.starts_with('-') || input.chars().any(char::is_whitespace) {
        return Err(AppError::invalid("Enter a repository URL, e.g. https://github.com/owner/repo"));
    }
    let url = if input.contains("://") || input.starts_with("git@") {
        input.to_string()
    } else if input.split('/').count() == 2 && !input.starts_with('.') {
        format!("https://github.com/{input}.git")
    } else {
        return Err(AppError::invalid("Enter a repository URL, e.g. https://github.com/owner/repo"));
    };
    let name = url
        .rsplit(['/', ':'])
        .next()
        .unwrap_or_default()
        .trim_end_matches(".git")
        .to_string();
    if name.is_empty() || name == "." || name == ".." {
        return Err(AppError::invalid("Could not work out a folder name from that URL"));
    }
    Ok((url, name))
}

/// Clones `input` into a new folder inside `parent`; returns the new repository path.
pub async fn clone(parent: &str, input: &str) -> Result<String> {
    let (url, name) = clone_target(input)?;
    let dest = std::path::Path::new(parent).join(&name);
    if dest.exists() {
        return Err(AppError::new("exists", format!("{} already exists", dest.display())));
    }
    run_ok(parent, &["clone", "--", &url, &name]).await?;
    Ok(dest.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clone_target_accepts_common_forms() {
        assert_eq!(
            clone_target("https://github.com/o/repo").unwrap(),
            ("https://github.com/o/repo".to_string(), "repo".to_string())
        );
        assert_eq!(
            clone_target("git@github.com:o/repo.git").unwrap(),
            ("git@github.com:o/repo.git".to_string(), "repo".to_string())
        );
        assert_eq!(
            clone_target("o/repo").unwrap(),
            ("https://github.com/o/repo.git".to_string(), "repo".to_string())
        );
        assert!(clone_target("--upload-pack=x").is_err());
        assert!(clone_target("just words").is_err());
    }

    fn git(dir: &std::path::Path, args: &[&str]) {
        let status = std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }

    fn scratch() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        git(dir.path(), &["init", "-q", "-b", "main"]);
        std::fs::write(dir.path().join("a.txt"), "one\n").unwrap();
        git(dir.path(), &["add", "."]);
        git(dir.path(), &["commit", "-qm", "init"]);
        git(dir.path(), &["branch", "other"]);
        dir
    }

    #[tokio::test]
    async fn move_collisions_lists_files_already_here() {
        let dir = scratch();
        let repo = dir.path().to_str().unwrap();
        let other = dir.path().join("wt");
        git(dir.path(), &["worktree", "add", "-q", other.to_str().unwrap(), "other"]);
        std::fs::write(other.join("secret.env"), "theirs\n").unwrap();
        git(&other, &["add", "secret.env"]);
        git(&other, &["commit", "-qm", "track env"]);
        std::fs::write(other.join("new.txt"), "n\n").unwrap();
        std::fs::write(other.join("staged.txt"), "s\n").unwrap();
        git(&other, &["add", "staged.txt"]);
        std::fs::write(other.join("solo.txt"), "s\n").unwrap();
        std::fs::write(dir.path().join(".git/info/exclude"), "secret.env\nstaged.txt\nwt/\n").unwrap();
        std::fs::write(dir.path().join("secret.env"), "mine\n").unwrap();
        std::fs::write(dir.path().join("staged.txt"), "mine\n").unwrap();
        std::fs::write(dir.path().join("new.txt"), "mine\n").unwrap();
        let hits = move_collisions(other.to_str().unwrap(), repo, "other").await.unwrap();
        assert_eq!(hits, vec!["new.txt".to_string(), "secret.env".to_string(), "staged.txt".to_string()]);
    }

    #[tokio::test]
    async fn move_collisions_catch_renames_and_files_in_the_way_of_folders() {
        let dir = scratch();
        let repo = dir.path().to_str().unwrap();
        let other = dir.path().join("wt");
        git(dir.path(), &["worktree", "add", "-q", other.to_str().unwrap(), "other"]);
        std::fs::create_dir(other.join("config")).unwrap();
        std::fs::write(other.join("config/settings.json"), "{}\n").unwrap();
        git(&other, &["add", "config"]);
        git(&other, &["commit", "-qm", "config"]);
        git(&other, &["mv", "a.txt", "renamed.env"]);
        std::fs::write(dir.path().join(".git/info/exclude"), "config\nrenamed.env\nwt/\n").unwrap();
        std::fs::write(dir.path().join("config"), "mine\n").unwrap();
        std::fs::write(dir.path().join("renamed.env"), "mine\n").unwrap();
        let hits = move_collisions(other.to_str().unwrap(), repo, "other").await.unwrap();
        assert_eq!(hits, vec!["config/settings.json".to_string(), "renamed.env".to_string()]);
    }

    #[tokio::test]
    async fn move_collisions_allow_a_tracked_folder_the_branch_turns_into_a_file() {
        let dir = scratch();
        let repo = dir.path().to_str().unwrap();
        std::fs::create_dir(dir.path().join("docs")).unwrap();
        std::fs::write(dir.path().join("docs/a.md"), "a\n").unwrap();
        git(dir.path(), &["add", "docs"]);
        git(dir.path(), &["commit", "-qm", "docs"]);
        let other = dir.path().join("wt");
        std::fs::write(dir.path().join(".git/info/exclude"), "wt/\n").unwrap();
        git(dir.path(), &["worktree", "add", "-q", "-b", "flat", other.to_str().unwrap()]);
        git(&other, &["rm", "-rq", "docs"]);
        std::fs::write(other.join("docs"), "flat\n").unwrap();
        git(&other, &["add", "docs"]);
        git(&other, &["commit", "-qm", "flat"]);
        let from = other.to_str().unwrap();
        std::fs::write(dir.path().join("docs/notes.local"), "mine\n").unwrap();
        assert_eq!(move_collisions(from, repo, "flat").await.unwrap(), vec!["docs".to_string()]);
        std::fs::remove_file(dir.path().join("docs/notes.local")).unwrap();
        assert!(move_collisions(from, repo, "flat").await.unwrap().is_empty());
        move_branch(from, repo, "flat", false, "").await.unwrap();
        assert_eq!(std::fs::read_to_string(dir.path().join("docs")).unwrap(), "flat\n");
    }

    #[tokio::test]
    async fn move_branch_carries_changes_and_ignores_a_same_named_tag() {
        let dir = scratch();
        let main = dir.path().to_str().unwrap();
        let other = dir.path().join("wt");
        std::fs::write(dir.path().join(".git/info/exclude"), "wt/\n").unwrap();
        git(dir.path(), &["tag", "other"]);
        git(dir.path(), &["worktree", "add", "-q", other.to_str().unwrap(), "other"]);
        std::fs::write(other.join("b.txt"), "b\n").unwrap();
        git(&other, &["add", "b.txt"]);
        git(&other, &["commit", "-qm", "b"]);
        std::fs::write(other.join("a.txt"), "edited\n").unwrap();
        std::fs::write(other.join("staged.txt"), "s\n").unwrap();
        git(&other, &["add", "staged.txt"]);
        std::fs::write(other.join("new.txt"), "n\n").unwrap();
        let from = other.to_str().unwrap();
        let moved = move_branch(from, main, "other", true, "diffity: test").await.unwrap();
        assert!(moved.carried);
        assert_eq!(moved.unapplied, None);
        assert!(on_branch(main, "other").await);
        assert_eq!(current_branch(from).await.unwrap(), None);
        assert!(dir.path().join("b.txt").exists());
        assert_eq!(std::fs::read_to_string(dir.path().join("a.txt")).unwrap(), "edited\n");
        assert!(dir.path().join("new.txt").exists());
        assert_eq!(run_ok(main, &["diff", "--cached", "--name-only"]).await.unwrap(), "staged.txt");
        assert!(!has_uncommitted(from).await.unwrap());
        assert_eq!(stash_top(main).await.unwrap(), None);
    }

    #[tokio::test]
    async fn move_branch_refuses_without_carry_when_changes_appeared() {
        let dir = scratch();
        let main = dir.path().to_str().unwrap();
        let other = dir.path().join("wt");
        std::fs::write(dir.path().join(".git/info/exclude"), "wt/\n").unwrap();
        git(dir.path(), &["worktree", "add", "-q", other.to_str().unwrap(), "other"]);
        std::fs::write(other.join("new.txt"), "n\n").unwrap();
        let error = move_branch(other.to_str().unwrap(), main, "other", false, "x").await.unwrap_err();
        assert_eq!(error.code, "changed");
        assert_eq!(current_branch(main).await.unwrap().as_deref(), Some("main"));
        assert!(other.join("new.txt").exists());
    }

    #[tokio::test]
    async fn stash_round_trip_with_untracked() {
        let dir = scratch();
        let repo = dir.path().to_str().unwrap();
        assert_eq!(stash_push(repo, "nothing").await.unwrap(), None);
        std::fs::write(dir.path().join("a.txt"), "two\n").unwrap();
        std::fs::write(dir.path().join("new.txt"), "n\n").unwrap();
        git(dir.path(), &["add", "a.txt"]);
        let sha = stash_push(repo, "diffity: test").await.unwrap().expect("stashed");
        assert!(!is_dirty(repo).await.unwrap());
        assert!(!dir.path().join("new.txt").exists());
        checkout(repo, "other").await.unwrap();
        assert_eq!(current_branch(repo).await.unwrap().as_deref(), Some("other"));
        checkout(repo, "main").await.unwrap();
        stash_restore(repo, &sha).await.unwrap();
        assert_eq!(std::fs::read_to_string(dir.path().join("a.txt")).unwrap(), "two\n");
        assert!(dir.path().join("new.txt").exists());
        let staged = run_ok(repo, &["diff", "--cached", "--name-only"]).await.unwrap();
        assert_eq!(staged, "a.txt");
        assert_eq!(stash_restore(repo, &sha).await.unwrap_err().code, "not_found");
    }

    #[tokio::test]
    async fn commit_paths_commits_only_the_picked_files() {
        let dir = scratch();
        let repo = dir.path().to_str().unwrap();
        git(dir.path(), &["config", "user.name", "t"]);
        git(dir.path(), &["config", "user.email", "t@t"]);
        std::fs::write(dir.path().join("gone.txt"), "g\n").unwrap();
        git(dir.path(), &["add", "gone.txt"]);
        git(dir.path(), &["commit", "-qm", "add gone"]);
        std::fs::write(dir.path().join("a.txt"), "two\n").unwrap();
        std::fs::write(dir.path().join("new [1].txt"), "n\n").unwrap();
        std::fs::remove_file(dir.path().join("gone.txt")).unwrap();
        std::fs::write(dir.path().join("keep.txt"), "k\n").unwrap();
        git(dir.path(), &["add", "keep.txt"]);

        let picked = vec!["a.txt".to_string(), "new [1].txt".to_string(), "gone.txt".to_string()];
        let out = commit_paths(repo, "picked", &picked).await.unwrap();
        assert!(out.ok, "{}", out.output);

        let committed = run_ok(repo, &["show", "--name-status", "--format=", "HEAD"]).await.unwrap();
        assert!(committed.contains("M\ta.txt"), "{committed}");
        assert!(committed.contains("A\tnew [1].txt"), "{committed}");
        assert!(committed.contains("D\tgone.txt"), "{committed}");
        assert!(!committed.contains("keep.txt"), "{committed}");
        let staged = run_ok(repo, &["diff", "--cached", "--name-only"]).await.unwrap();
        assert_eq!(staged, "keep.txt");
        assert_eq!(commit_paths(repo, "none", &[]).await.err().map(|e| e.code), Some("invalid".to_string()));
    }

    #[tokio::test]
    async fn checkout_refuses_dirty_tree_and_options() {
        let dir = scratch();
        let repo = dir.path().to_str().unwrap();
        assert_eq!(checkout(repo, "--orphan").await.unwrap_err().code, "invalid");
        std::fs::write(dir.path().join("a.txt"), "dirty\n").unwrap();
        assert_eq!(checkout(repo, "other").await.unwrap_err().code, "dirty");
    }

    #[tokio::test]
    async fn reads_upstream_and_ancestry() {
        let dir = scratch();
        let repo = dir.path().to_str().unwrap();
        assert_eq!(upstream_of(repo, "main").await.unwrap(), None);
        git(dir.path(), &["config", "branch.main.remote", "fork"]);
        git(dir.path(), &["config", "branch.main.merge", "refs/heads/main"]);
        assert_eq!(upstream_of(repo, "main").await.unwrap(), Some(("fork".into(), "refs/heads/main".into())));
        std::fs::write(dir.path().join("a.txt"), "two\n").unwrap();
        git(dir.path(), &["commit", "-qam", "two"]);
        assert!(is_ancestor(repo, "other", "main").await.unwrap());
        assert!(!is_ancestor(repo, "main", "other").await.unwrap());
    }
}
