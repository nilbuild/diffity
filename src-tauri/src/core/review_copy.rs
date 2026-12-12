use std::path::{Path, PathBuf};
use std::process::Stdio;

use sha2::{Digest, Sha256};

use crate::core::error::{AppError, Result};
use crate::core::git;

pub const VIEW_REF_PREFIX: &str = "refs/diffity/pr/";

pub fn root(data_dir: &Path) -> PathBuf {
    data_dir.join("review-copies")
}

pub fn viewed_pr_number(view: &str) -> Option<u64> {
    let (_, head) = view.split_once("...")?;
    head.strip_prefix(VIEW_REF_PREFIX)?.parse().ok()
}

pub fn path_for(root: &Path, repo: &Path, number: u64) -> PathBuf {
    let name = repo
        .file_name()
        .and_then(|n| n.to_str())
        .map(|n| n.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '-' }).collect::<String>())
        .unwrap_or_else(|| "repo".into());
    let hash = Sha256::digest(repo.to_string_lossy().as_bytes());
    let short: String = hash.iter().take(5).map(|b| format!("{b:02x}")).collect();
    root.join(format!("{name}-{short}")).join(format!("pr-{number}"))
}

fn quiet_git(dir: &Path, args: &[&str]) -> Result<String> {
    let out = crate::host_process::command("git")
        .current_dir(dir)
        .args(["-c", "core.quotepath=off", "-c", "core.hooksPath=/dev/null", "-c", "submodule.recurse=false"])
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_LFS_SKIP_SMUDGE", "1")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .output()
        .map_err(|e| AppError::io(format!("failed to run git: {e}")))?;
    if !out.status.success() {
        let cmd = args.first().copied().unwrap_or("");
        return Err(AppError::git_failed(format!("git {cmd} failed: {}", String::from_utf8_lossy(&out.stderr).trim())));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

pub fn pr_sha(repo: &Path, number: u64) -> Result<String> {
    git::run_trim(repo, &["rev-parse", "--verify", "--quiet", &format!("{VIEW_REF_PREFIX}{number}^{{commit}}")])
        .map_err(|_| AppError::invalid_ref(format!("PR #{number} hasn't been fetched; open it again")))
}

pub fn copy_sha(dir: &Path) -> Option<String> {
    if !dir.join(".git").exists() {
        return None;
    }
    git::run_trim(dir, &["rev-parse", "HEAD"]).ok()
}

fn canonical(path: &Path) -> Option<PathBuf> {
    path.canonicalize().ok()
}

fn listed(repo: &Path, dir: &Path) -> Result<bool> {
    let Some(dir) = canonical(dir) else {
        return Ok(false);
    };
    Ok(git::list_worktrees(repo)?
        .iter()
        .any(|tree| !tree.is_main && canonical(Path::new(&tree.path)).is_some_and(|p| p == dir)))
}

pub fn ensure(repo: &Path, root: &Path, dir: &Path, sha: &str) -> Result<()> {
    if !inside(root, dir) {
        return Err(AppError::invalid(format!("{} is outside {}", dir.display(), root.display())));
    }
    if dir.exists() && !listed(repo, dir)? {
        remove_dir(root, dir)?;
    }
    if !dir.exists() {
        if let Some(parent) = dir.parent() {
            std::fs::create_dir_all(parent).map_err(|e| AppError::io(format!("could not create {}: {e}", parent.display())))?;
        }
        let path = dir.to_string_lossy().into_owned();
        let _ = quiet_git(repo, &["worktree", "prune"]);
        quiet_git(repo, &["worktree", "add", "--detach", "--force", &path, sha])?;
        return Ok(());
    }
    if copy_sha(dir).as_deref() == Some(sha) && quiet_git(dir, &["status", "--porcelain", "--ignored=no"])?.is_empty() {
        return Ok(());
    }
    quiet_git(dir, &["checkout", "--detach", "--force", sha])?;
    quiet_git(dir, &["clean", "-fdx", "--quiet"])?;
    Ok(())
}

/// The `pr-<n>` number and copies root of a path laid out like `path_for`'s, before checking whose copy it is.
fn copy_parts(dir: &Path) -> Option<(&Path, u64)> {
    let number = dir.file_name()?.to_str()?.strip_prefix("pr-")?.parse().ok()?;
    let root = dir.parent()?.parent()?;
    (root.file_name()? == "review-copies").then_some((root, number))
}

/// Which of `repos` `dir` is the review copy of.
pub fn source_among<'a>(dir: &str, repos: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    let (root, number) = copy_parts(Path::new(dir))?;
    repos.into_iter().find(|repo| path_for(root, Path::new(repo), number) == Path::new(dir))
}

/// The repository `dir` is a review copy of; `None` when it isn't one. Agents run in the copy, so anything they
/// name by their working folder belongs to this repository.
pub fn source_repo(dir: &Path) -> Option<PathBuf> {
    copy_parts(dir)?;
    let common = git::run_trim(dir, &["rev-parse", "--path-format=absolute", "--git-common-dir"]).ok()?;
    Path::new(&common).parent().map(Path::to_path_buf)
}

pub fn is_copy(root: &Path, path: &Path) -> bool {
    let root = canonical(root).unwrap_or_else(|| root.to_path_buf());
    let path = canonical(path).unwrap_or_else(|| path.to_path_buf());
    path.starts_with(&root)
}

fn inside(root: &Path, dir: &Path) -> bool {
    let root = canonical(root).unwrap_or_else(|| root.to_path_buf());
    let parent = dir.parent().and_then(canonical).or_else(|| dir.parent().map(Path::to_path_buf));
    parent.is_some_and(|p| p.starts_with(&root)) && dir.file_name().is_some_and(|n| n.to_string_lossy().starts_with("pr-"))
}

fn remove_dir(root: &Path, dir: &Path) -> Result<()> {
    if !inside(root, dir) {
        return Err(AppError::invalid(format!("{} is outside {}", dir.display(), root.display())));
    }
    std::fs::remove_dir_all(dir).map_err(|e| AppError::io(format!("could not remove {}: {e}", dir.display())))
}

pub fn remove(repo: &Path, root: &Path, dir: &Path) -> Result<()> {
    if !dir.exists() {
        return Ok(());
    }
    if listed(repo, dir)? {
        let path = dir.to_string_lossy().into_owned();
        quiet_git(repo, &["worktree", "remove", "--force", &path])?;
        return Ok(());
    }
    remove_dir(root, dir)
}

fn used_marker(dir: &Path) -> PathBuf {
    dir.with_extension("used")
}

pub fn mark_used(dir: &Path) {
    let _ = std::fs::write(used_marker(dir), "");
}

fn owner_repo(dir: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(dir.join(".git")).ok()?;
    let gitdir = PathBuf::from(text.trim().strip_prefix("gitdir:")?.trim());
    let dot_git = gitdir.parent()?.parent()?;
    (dot_git.file_name()? == ".git").then(|| dot_git.parent().map(Path::to_path_buf)).flatten()
}

pub fn prune_unused(root: &Path, max_age: std::time::Duration) -> usize {
    let Ok(repos) = std::fs::read_dir(root) else {
        return 0;
    };
    let mut removed = 0;
    for repo_dir in repos.flatten() {
        let Ok(entries) = std::fs::read_dir(repo_dir.path()) else {
            continue;
        };
        for entry in entries.flatten() {
            let dir = entry.path();
            if !dir.is_dir() || !entry.file_name().to_string_lossy().starts_with("pr-") {
                continue;
            }
            let marker = used_marker(&dir);
            let last = std::fs::metadata(&marker).or_else(|_| std::fs::metadata(&dir)).and_then(|m| m.modified()).ok();
            let stale = last.and_then(|t| t.elapsed().ok()).is_none_or(|age| age >= max_age);
            if !stale {
                continue;
            }
            let gone = match owner_repo(&dir) {
                Some(repo) if repo.exists() => remove(&repo, root, &dir),
                _ => remove_dir(root, &dir),
            };
            if gone.is_ok() {
                let _ = std::fs::remove_file(&marker);
                removed += 1;
            }
        }
        let _ = std::fs::remove_dir(repo_dir.path());
    }
    removed
}

pub fn project_instructions(dir: &Path) -> String {
    let mut out = Vec::new();
    for name in ["CLAUDE.md", "AGENTS.md"] {
        let path = dir.join(name);
        let regular = std::fs::symlink_metadata(&path).map(|m| m.file_type().is_file()).unwrap_or(false);
        if !regular {
            continue;
        }
        if let Ok(text) = std::fs::read_to_string(&path) {
            let text = text.trim();
            if !text.is_empty() {
                out.push(text.chars().take(20_000).collect::<String>());
            }
        }
    }
    out.join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git_in(dir: &Path, args: &[&str]) {
        let ok = std::process::Command::new("git").current_dir(dir).args(args).output().unwrap().status.success();
        assert!(ok, "git {args:?}");
    }

    fn repo_with_pr() -> (tempfile::TempDir, PathBuf, String) {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("app");
        std::fs::create_dir_all(&repo).unwrap();
        git_in(&repo, &["init", "-q", "-b", "main"]);
        git_in(&repo, &["config", "user.email", "t@example.com"]);
        git_in(&repo, &["config", "user.name", "T"]);
        std::fs::write(repo.join("a.txt"), "one\n").unwrap();
        git_in(&repo, &["add", "."]);
        git_in(&repo, &["commit", "-q", "-m", "one"]);
        std::fs::write(repo.join("a.txt"), "two\n").unwrap();
        git_in(&repo, &["commit", "-q", "-am", "two"]);
        let sha = git::run_trim(&repo, &["rev-parse", "HEAD"]).unwrap();
        git_in(&repo, &["update-ref", "refs/diffity/pr/7", &sha]);
        git_in(&repo, &["reset", "-q", "--hard", "HEAD~1"]);
        (tmp, repo, sha)
    }

    #[test]
    fn reads_the_pr_number_of_a_view() {
        assert_eq!(viewed_pr_number("origin/main...refs/diffity/pr/12"), Some(12));
        assert_eq!(viewed_pr_number("origin/main...HEAD"), None);
        assert_eq!(viewed_pr_number("refs/diffity/pr/12"), None);
    }

    #[test]
    fn copies_are_per_repo_and_pr() {
        let root = Path::new("/copies");
        let a = path_for(root, Path::new("/work/app"), 3);
        let b = path_for(root, Path::new("/other/app"), 3);
        assert_ne!(a, b);
        assert_eq!(a, path_for(root, Path::new("/work/app"), 3));
        assert!(a.ends_with("pr-3"));
    }

    #[test]
    fn makes_refreshes_and_removes_a_copy_without_touching_the_checkout() {
        let (tmp, repo, sha) = repo_with_pr();
        let root = tmp.path().join("copies");
        let dir = path_for(&root, &repo, 7);
        ensure(&repo, &root, &dir, &sha).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "two\n");
        assert_eq!(std::fs::read_to_string(repo.join("a.txt")).unwrap(), "one\n");
        assert_eq!(git::current_branch(&repo).unwrap().as_deref(), Some("main"));

        std::fs::write(dir.join("a.txt"), "scribbled\n").unwrap();
        std::fs::write(dir.join("junk.txt"), "x").unwrap();
        ensure(&repo, &root, &dir, &sha).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "two\n");
        assert!(!dir.join("junk.txt").exists());

        let first = git::run_trim(&repo, &["rev-parse", "HEAD"]).unwrap();
        ensure(&repo, &root, &dir, &first).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "one\n");

        remove(&repo, &root, &dir).unwrap();
        assert!(!dir.exists());
        assert!(!listed(&repo, &dir).unwrap());
    }

    #[test]
    fn never_runs_the_repos_hooks() {
        let (tmp, repo, sha) = repo_with_pr();
        let hooks = repo.join(".git/hooks");
        std::fs::create_dir_all(&hooks).unwrap();
        let marker = tmp.path().join("ran");
        let hook = hooks.join("post-checkout");
        std::fs::write(&hook, format!("#!/bin/sh\ntouch {}\n", marker.display())).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let root = tmp.path().join("copies");
        let dir = path_for(&root, &repo, 7);
        ensure(&repo, &root, &dir, &sha).unwrap();
        assert!(!marker.exists(), "post-checkout hook ran");
    }

    #[test]
    fn replaces_a_half_made_copy_and_refuses_paths_outside_the_root() {
        let (tmp, repo, sha) = repo_with_pr();
        let root = tmp.path().join("copies");
        let dir = path_for(&root, &repo, 7);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("partial"), "").unwrap();
        ensure(&repo, &root, &dir, &sha).unwrap();
        assert!(!dir.join("partial").exists());
        assert!(dir.join("a.txt").exists());

        let outside = tmp.path().join("elsewhere").join("pr-7");
        assert!(ensure(&repo, &root, &outside, &sha).is_err());
        assert!(remove(&repo, &root, &repo).is_err());
        assert!(repo.exists());
    }

    #[test]
    fn prunes_copies_nobody_used_and_keeps_recent_ones() {
        let (tmp, repo, sha) = repo_with_pr();
        let root = tmp.path().join("copies");
        let dir = path_for(&root, &repo, 7);
        ensure(&repo, &root, &dir, &sha).unwrap();
        mark_used(&dir);
        assert_eq!(owner_repo(&dir).and_then(|p| p.canonicalize().ok()), repo.canonicalize().ok());
        assert_eq!(prune_unused(&root, std::time::Duration::from_secs(3600)), 0);
        assert!(dir.exists());
        assert_eq!(prune_unused(&root, std::time::Duration::ZERO), 1);
        assert!(!dir.exists());
        assert!(!listed(&repo, &dir).unwrap());
        assert!(repo.join("a.txt").exists());
    }

    #[test]
    fn reads_instructions_but_not_through_a_symlink() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("CLAUDE.md"), "Use tabs.").unwrap();
        assert_eq!(project_instructions(tmp.path()), "Use tabs.");
        std::fs::remove_file(tmp.path().join("CLAUDE.md")).unwrap();
        std::fs::write(tmp.path().join("secret"), "token").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(tmp.path().join("secret"), tmp.path().join("AGENTS.md")).unwrap();
        assert_eq!(project_instructions(tmp.path()), "");
    }
}
