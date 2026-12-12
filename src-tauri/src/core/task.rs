//! Tasks: an agent working on its own branch in a worktree Diffity creates under `~/.diffity/worktrees`, reviewed
//! in rounds. Each agent run ends in a commit on the task branch (a round), so "what changed since I last looked"
//! is a plain git diff and nothing is lost when the folder is archived.

use std::path::{Path, PathBuf};

use rusqlite::{params, OptionalExtension, Row};
use serde::{Deserialize, Serialize};

use crate::core::error::{AppError, Result};
use crate::core::git;
use crate::core::store::{new_id, now, Store};

pub const BRANCH_PREFIX: &str = "diffity/";

pub const PR_BRANCH_CONFIG: &str = "diffityPr";

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum TaskState {
    /// The setup command (`pnpm install`…) is running; the agent starts when it passes.
    SettingUp,
    /// The agent is (or was last) working; the live state comes from the app's runs.
    Working,
    /// A round finished that you haven't opened yet.
    Ready,
    /// Nothing new since you last opened the task.
    Idle,
    /// The last run stopped with an error.
    Failed,
}

impl TaskState {
    fn as_str(self) -> &'static str {
        match self {
            TaskState::SettingUp => "settingUp",
            TaskState::Working => "working",
            TaskState::Ready => "ready",
            TaskState::Idle => "idle",
            TaskState::Failed => "failed",
        }
    }

    fn parse(value: &str) -> TaskState {
        match value {
            "settingUp" => TaskState::SettingUp,
            "ready" => TaskState::Ready,
            "idle" => TaskState::Idle,
            "failed" => TaskState::Failed,
            _ => TaskState::Working,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum TaskKind {
    Task,
    Pr,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Task {
    pub id: String,
    /// The repository's main checkout.
    pub repo_path: String,
    /// The task's worktree folder.
    pub path: String,
    pub branch: String,
    pub base_ref: String,
    pub base_sha: String,
    pub title: String,
    pub prompt: String,
    pub agent_id: String,
    pub state: TaskState,
    /// Created by Diffity, so archiving may remove its folder.
    pub owned: bool,
    pub pr_number: Option<i64>,
    pub pr_url: Option<String>,
    /// Shipped: merged locally or its pull request was merged.
    pub merged_at: Option<String>,
    pub rounds: i64,
    pub last_round_sha: Option<String>,
    /// The newest round you had reviewed when the agent started again (0 when none); "since last review" diffs
    /// from its commit.
    pub reviewed_round: i64,
    pub reviewed_sha: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub archived_at: Option<String>,
    /// The folder was deleted outside Diffity; restoring recreates it from the branch.
    pub missing: bool,
    pub kind: TaskKind,
}

#[derive(Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct NewTask {
    pub repo_path: String,
    pub title: String,
    pub prompt: String,
    pub agent_id: String,
    pub base_ref: String,
    #[serde(default)]
    pub branch: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct TaskRound {
    pub round: i64,
    pub commit_sha: String,
}

/// Where task folders go: `~/.diffity/worktrees` (no spaces, unlike Application Support, so setup scripts and tools
/// that split on spaces keep working).
pub fn default_root(dev: bool) -> PathBuf {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    home.join(if dev { ".diffity-dev" } else { ".diffity" }).join("worktrees")
}

/// `Add a reset() to the store!` → `add-a-reset-to-the-store`, at most six words.
pub fn slugify(title: &str) -> String {
    let words: Vec<String> = title
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .take(6)
        .map(|w| w.to_ascii_lowercase())
        .collect();
    let slug = words.join("-");
    if slug.is_empty() {
        return "task".to_string();
    }
    slug.chars().take(48).collect::<String>().trim_end_matches('-').to_string()
}

const SELECT: &str = "SELECT t.id, t.repo_path, t.path, t.branch, t.base_ref, t.base_sha, t.title, t.prompt, t.agent_id, t.state,
  t.owned, t.pr_number, t.created_at, t.updated_at, t.archived_at,
  (SELECT count(*) FROM task_rounds r WHERE r.task_id = t.id),
  (SELECT r.commit_sha FROM task_rounds r WHERE r.task_id = t.id ORDER BY r.round DESC LIMIT 1),
  t.pr_url, t.merged_at,
  (SELECT coalesce(max(r.round), 0) FROM task_rounds r WHERE r.task_id = t.id AND r.reviewed_at IS NOT NULL),
  coalesce(t.reviewed_head, (SELECT r.commit_sha FROM task_rounds r WHERE r.task_id = t.id AND r.reviewed_at IS NOT NULL ORDER BY r.round DESC LIMIT 1)),
  t.kind
FROM tasks t";

fn from_row(r: &Row) -> rusqlite::Result<Task> {
    let state: String = r.get(9)?;
    Ok(Task {
        id: r.get(0)?,
        repo_path: r.get(1)?,
        path: r.get(2)?,
        branch: r.get(3)?,
        base_ref: r.get(4)?,
        base_sha: r.get(5)?,
        title: r.get(6)?,
        prompt: r.get(7)?,
        agent_id: r.get(8)?,
        state: TaskState::parse(&state),
        owned: r.get::<_, i64>(10)? != 0,
        pr_number: r.get(11)?,
        created_at: r.get(12)?,
        updated_at: r.get(13)?,
        archived_at: r.get(14)?,
        rounds: r.get(15)?,
        last_round_sha: r.get(16)?,
        pr_url: r.get(17)?,
        merged_at: r.get(18)?,
        reviewed_round: r.get(19)?,
        reviewed_sha: r.get(20)?,
        missing: false,
        kind: if r.get::<_, String>(21)? == "pr" { TaskKind::Pr } else { TaskKind::Task },
    })
    .map(|mut task| {
        task.missing = task.archived_at.is_none() && !Path::new(&task.path).exists();
        task
    })
}

pub fn get(store: &Store, id: &str) -> Result<Task> {
    let conn = store.conn()?;
    conn.query_row(&format!("{SELECT} WHERE t.id = ?1"), [id], from_row)
        .optional()?
        .ok_or_else(|| AppError::not_found(format!("task {id} not found")))
}

pub fn find_by_path(store: &Store, path: &str) -> Result<Option<Task>> {
    let conn = store.conn()?;
    Ok(conn
        .query_row(&format!("{SELECT} WHERE t.path = ?1 AND t.archived_at IS NULL"), [path], from_row)
        .optional()?)
}

/// Active tasks, newest first; every repository's when `repo_path` is `None`.
pub fn list(store: &Store, repo_path: Option<&str>) -> Result<Vec<Task>> {
    let conn = store.conn()?;
    let mut stmt = conn.prepare(&format!(
        "{SELECT} WHERE t.archived_at IS NULL AND (?1 IS NULL OR t.repo_path = ?1) ORDER BY t.created_at DESC"
    ))?;
    let rows = stmt.query_map(params![repo_path], from_row)?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

/// Archived tasks of a repository, newest first.
pub fn list_archived(store: &Store, repo_path: &str) -> Result<Vec<Task>> {
    let conn = store.conn()?;
    let mut stmt = conn.prepare(&format!("{SELECT} WHERE t.archived_at IS NOT NULL AND t.repo_path = ?1 ORDER BY t.archived_at DESC LIMIT 50"))?;
    let rows = stmt.query_map([repo_path], from_row)?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

/// Marks every round so far as reviewed, and remembers the folder's commit at this point: the next "since last review"
/// view starts there, so a merge from the base made after it isn't shown as the task's work.
pub fn mark_reviewed(store: &Store, id: &str) -> Result<()> {
    let task = get(store, id)?;
    let head = git::run_trim(Path::new(&task.path), &["rev-parse", "HEAD"]).ok();
    let conn = store.conn()?;
    conn.execute("UPDATE task_rounds SET reviewed_at = ?2 WHERE task_id = ?1 AND reviewed_at IS NULL", params![id, now()])?;
    conn.execute("UPDATE tasks SET reviewed_head = ?2 WHERE id = ?1", params![id, head])?;
    Ok(())
}

pub fn set_pr(store: &Store, id: &str, number: i64, url: &str) -> Result<Task> {
    store.conn()?.execute(
        "UPDATE tasks SET pr_number = ?2, pr_url = ?3, updated_at = ?4 WHERE id = ?1",
        params![id, number, url, now()],
    )?;
    get(store, id)
}

pub fn set_ended(store: &Store, id: &str, ended: &str) -> Result<Task> {
    let at = now();
    store.conn()?.execute(
        "UPDATE tasks SET merged_at = coalesce(merged_at, ?2), ended = coalesce(ended, ?3), updated_at = ?2 WHERE id = ?1",
        params![id, at, ended],
    )?;
    get(store, id)
}

pub fn set_merged(store: &Store, id: &str) -> Result<Task> {
    let at = now();
    store
        .conn()?
        .execute("UPDATE tasks SET merged_at = coalesce(merged_at, ?2), updated_at = ?2 WHERE id = ?1", params![id, at])?;
    get(store, id)
}

/// A run or setup that was going when Diffity quit can't finish: mark it failed so its task offers a retry.
pub fn fail_interrupted(store: &Store) -> Result<usize> {
    Ok(store.conn()?.execute(
        "UPDATE tasks SET state = ?1, updated_at = ?2 WHERE archived_at IS NULL AND state IN (?3, ?4)",
        params![TaskState::Failed.as_str(), now(), TaskState::Working.as_str(), TaskState::SettingUp.as_str()],
    )?)
}

pub fn set_state(store: &Store, id: &str, state: TaskState) -> Result<Task> {
    store
        .conn()?
        .execute("UPDATE tasks SET state = ?2, updated_at = ?3 WHERE id = ?1", params![id, state.as_str(), now()])?;
    get(store, id)
}

pub fn rename(store: &Store, id: &str, title: &str) -> Result<Task> {
    let title = title.trim();
    if title.is_empty() {
        return Err(AppError::invalid("a task needs a title"));
    }
    store
        .conn()?
        .execute("UPDATE tasks SET title = ?2, updated_at = ?3 WHERE id = ?1", params![id, title, now()])?;
    get(store, id)
}

/// The repository's main checkout for any of its working trees.
pub fn main_checkout(repo: &Path) -> Result<String> {
    let trees = git::list_worktrees(repo)?;
    if let Some(main) = trees.into_iter().find(|tree| tree.is_main) {
        return Ok(main.path);
    }
    git::run_trim(repo, &["rev-parse", "--show-toplevel"])
}

fn branch_exists(repo: &Path, branch: &str) -> bool {
    git::run_opt(repo, &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{branch}")])
        .ok()
        .flatten()
        .is_some()
}

fn unique_branch(repo: &Path, wanted: &str) -> String {
    if !branch_exists(repo, wanted) {
        return wanted.to_string();
    }
    (2..).map(|n| format!("{wanted}-{n}")).find(|b| !branch_exists(repo, b)).unwrap_or_default()
}

/// A folder name nobody uses: not on disk and not recorded for any task, archived ones included (they may be restored).
fn unique_dir(store: &Store, parent: &Path, slug: &str) -> Result<PathBuf> {
    let conn = store.conn()?;
    let taken = |p: &Path| -> bool {
        p.exists()
            || conn
                .query_row("SELECT 1 FROM tasks WHERE path = ?1", [p.to_string_lossy()], |_| Ok(()))
                .optional()
                .ok()
                .flatten()
                .is_some()
    };
    let first = parent.join(slug);
    if !taken(&first) {
        return Ok(first);
    }
    Ok((2..).map(|n| parent.join(format!("{slug}-{n}"))).find(|p| !taken(p)).unwrap_or(first))
}

fn valid_branch(repo: &Path, branch: &str) -> bool {
    git::run_opt(repo, &["check-ref-format", "--branch", branch]).ok().flatten().is_some()
}

/// `.diffity/workspace.json` in the main checkout: what a new task folder needs. Every field is optional.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct TaskConfig {
    /// Extra files to copy from your checkout (`.env*`, `apps/web/.env.local`, `config/*.local.json`).
    #[serde(default)]
    pub copy: Vec<String>,
    /// Runs in the new folder before the agent starts (`pnpm install`).
    #[serde(default)]
    pub setup: Option<String>,
    /// Runs in the folder before it is archived (`docker compose down`).
    #[serde(default)]
    pub archive: Option<String>,
    /// Not in the file: a setup command guessed from the lockfile, for the New task dialog to offer.
    #[serde(default, skip_deserializing)]
    pub suggested_setup: Option<String>,
    /// Whether `.diffity/workspace.json` exists.
    #[serde(default, skip_deserializing)]
    pub from_file: bool,
}

const LOCKFILES: [(&str, &str); 8] = [
    ("pnpm-lock.yaml", "pnpm install"),
    ("bun.lock", "bun install"),
    ("bun.lockb", "bun install"),
    ("yarn.lock", "yarn install"),
    ("package-lock.json", "npm ci"),
    ("uv.lock", "uv sync"),
    ("poetry.lock", "poetry install"),
    ("Gemfile.lock", "bundle install"),
];

pub fn config(repo: &Path) -> TaskConfig {
    let file = repo.join(".diffity").join("workspace.json");
    let mut config = std::fs::read_to_string(&file)
        .ok()
        .and_then(|text| match serde_json::from_str::<TaskConfig>(&text) {
            Ok(config) => Some(config),
            Err(e) => {
                tracing::warn!("task: ignoring {}: {e}", file.display());
                None
            }
        })
        .map(|config| TaskConfig { from_file: true, ..config })
        .unwrap_or_default();
    config.suggested_setup = LOCKFILES
        .iter()
        .find(|(lock, _)| repo.join(lock).is_file())
        .map(|(_, command)| command.to_string());
    config
}

/// Files under `repo` matching `pattern`: a relative path, optionally with one `*` in its last part.
fn matching_files(repo: &Path, pattern: &str) -> Vec<String> {
    let pattern = pattern.trim().trim_start_matches("./");
    if pattern.is_empty() || pattern.starts_with('/') || pattern.split('/').any(|part| part == "..") {
        return Vec::new();
    }
    let (dir, name) = pattern.rsplit_once('/').unwrap_or(("", pattern));
    let Some((prefix, suffix)) = name.split_once('*') else {
        return if repo.join(pattern).is_file() { vec![pattern.to_string()] } else { Vec::new() };
    };
    let Ok(entries) = std::fs::read_dir(repo.join(dir)) else {
        return Vec::new();
    };
    let mut found: Vec<String> = entries
        .filter_map(|entry| entry.ok())
        .filter(|entry| entry.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|file| file.starts_with(prefix) && file.ends_with(suffix) && file.len() >= prefix.len() + suffix.len())
        .map(|file| if dir.is_empty() { file } else { format!("{dir}/{file}") })
        .collect();
    found.sort();
    found
}

/// Whether git ignores `name` in `repo`. Only ignored files are copied into a task, so a round can never commit them.
fn ignored(repo: &Path, name: &str) -> bool {
    git::run_opt(repo, &["check-ignore", "-q", "--", name]).ok().flatten().is_some()
}

/// Copies files the checkout has but a fresh worktree lacks. Skips symlinks, anything resolving outside the repository,
/// and files git doesn't ignore (they would be committed by the next round and pushed with the PR).
fn copy_into(repo: &Path, dir: &Path, files: &[String]) {
    let Some(root) = canonical(repo) else {
        return;
    };
    for name in files {
        let source = repo.join(name);
        let target = dir.join(name);
        if target.exists() {
            continue;
        }
        if source.symlink_metadata().map(|m| m.file_type().is_symlink()).unwrap_or(true) {
            tracing::warn!("task: not copying {name}: it is a symlink or missing");
            continue;
        }
        if !canonical(&source).is_some_and(|real| real.starts_with(&root)) {
            tracing::warn!("task: not copying {name}: it resolves outside the repository");
            continue;
        }
        if !ignored(repo, name) {
            tracing::warn!("task: not copying {name}: git doesn't ignore it, so a round would commit it");
            continue;
        }
        if let Some(parent) = target.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Err(e) = std::fs::copy(repo.join(name), &target) {
            tracing::warn!("task: could not copy {name}: {e}");
        }
    }
}

/// Gitignored env files at the top of the checkout (`.env`, `.env.local`, `.env.development.local`…), which a fresh
/// worktree lacks. Tracked ones and templates (`.env.example`) are already in the worktree.
fn env_files(repo: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(repo) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .filter_map(|entry| entry.ok())
        .filter(|entry| entry.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| name == ".env" || name.starts_with(".env."))
        .filter(|name| ![".example", ".sample", ".template", ".dist"].iter().any(|s| name.ends_with(s)))
        .collect();
    names.retain(|name| ignored(repo, name));
    names.sort();
    names
}

pub fn create(store: &Store, root: &Path, input: &NewTask) -> Result<Task> {
    let title = input.title.trim();
    if title.is_empty() {
        return Err(AppError::invalid("a task needs a title"));
    }
    let main = main_checkout(Path::new(&input.repo_path))?;
    let repo = Path::new(&main);
    let base_sha = git::run_trim(repo, &["rev-parse", "--verify", &format!("{}^{{commit}}", input.base_ref)])
        .map_err(|_| AppError::invalid_ref(format!("{} is not a branch or commit in this repository", input.base_ref)))?;
    let slug = slugify(title);
    let wanted = input
        .branch
        .as_deref()
        .map(str::trim)
        .filter(|b| !b.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("{BRANCH_PREFIX}{slug}"));
    if !valid_branch(repo, &wanted) {
        return Err(AppError::invalid(format!("`{wanted}` is not a valid branch name")));
    }
    let branch = unique_branch(repo, &wanted);
    let repo_name = repo.file_name().and_then(|n| n.to_str()).unwrap_or("repo");
    let parent = root.join(repo_name);
    std::fs::create_dir_all(&parent).map_err(|e| AppError::io(format!("could not create {}: {e}", parent.display())))?;
    let parent = parent.canonicalize().unwrap_or(parent);
    let dir = unique_dir(store, &parent, &slug)?;
    let dir_str = dir.to_string_lossy().into_owned();
    git::run(repo, &["worktree", "add", "-b", &branch, &dir_str, &base_sha])?;
    copy_into(repo, &dir, &env_files(repo));
    let extra: Vec<String> = config(repo).copy.iter().flat_map(|pattern| matching_files(repo, pattern)).collect();
    copy_into(repo, &dir, &extra);
    let path = git::run_trim(&dir, &["rev-parse", "--show-toplevel"]).unwrap_or(dir_str);
    let id = new_id();
    let at = now();
    store.conn()?.execute(
        "INSERT INTO tasks (id, repo_path, path, branch, base_ref, base_sha, title, prompt, agent_id, state, owned, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 1, ?11, ?11)",
        params![id, main, path, branch, input.base_ref, base_sha, title, input.prompt, input.agent_id, TaskState::Working.as_str(), at],
    )?;
    get(store, &id)
}

/// Tracks a worktree you made yourself as a task. Diffity never removes its folder (`owned` is false); archiving
/// only stops tracking it.
pub fn adopt(store: &Store, path: &str, base_ref: &str) -> Result<Task> {
    let dir = Path::new(path);
    let top = git::run_trim(dir, &["rev-parse", "--show-toplevel"])?;
    if find_by_path(store, &top)?.is_some() {
        return Err(AppError::invalid("this folder is already a task"));
    }
    let main = main_checkout(dir)?;
    if Path::new(&main).canonicalize().ok() == Path::new(&top).canonicalize().ok() {
        return Err(AppError::invalid("your main checkout can't be a task"));
    }
    let branch = git::current_branch(dir)?.ok_or_else(|| AppError::invalid("the worktree has no branch checked out"))?;
    let base_sha = git::run_trim(dir, &["rev-parse", "--verify", &format!("{base_ref}^{{commit}}")])?;
    let title = branch.rsplit('/').next().unwrap_or(&branch).replace(['-', '_'], " ");
    let id = new_id();
    let at = now();
    store.conn()?.execute(
        "DELETE FROM tasks WHERE path = ?1 AND archived_at IS NOT NULL",
        params![top],
    )?;
    store.conn()?.execute(
        "INSERT INTO tasks (id, repo_path, path, branch, base_ref, base_sha, title, prompt, agent_id, state, owned, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, '', 'claude', ?8, 0, ?9, ?9)",
        params![id, main, top, branch, base_ref, base_sha, title, TaskState::Idle.as_str(), at],
    )?;
    get(store, &id)
}

fn git_identity_args(repo: &Path) -> Vec<&'static str> {
    let has_email = git::run_trim(repo, &["config", "user.email"]).is_ok_and(|v| !v.is_empty());
    if has_email {
        return Vec::new();
    }
    vec!["-c", "user.name=Diffity", "-c", "user.email=diffity@localhost"]
}

/// Commits everything in the task folder as the next round. `None` when the run changed nothing.
/// Hooks are skipped so a round can't fail halfway through the loop; they run on the commit that ships.
/// Files of an open merge that still have conflict markers in them.
fn unresolved_conflicts(dir: &Path) -> Result<Vec<String>> {
    if git::run_opt(dir, &["rev-parse", "--verify", "--quiet", "MERGE_HEAD"])?.is_none() {
        return Ok(Vec::new());
    }
    let unmerged = git::run(dir, &["diff", "--name-only", "--diff-filter=U"])?;
    Ok(unmerged
        .lines()
        .filter(|file| !file.is_empty())
        .filter(|file| {
            std::fs::read(dir.join(file))
                .map(|bytes| String::from_utf8_lossy(&bytes).lines().any(|line| line.starts_with("<<<<<<<") || line.starts_with(">>>>>>>")))
                .unwrap_or(false)
        })
        .map(str::to_string)
        .collect())
}

pub fn commit_round(store: &Store, id: &str) -> Result<Option<TaskRound>> {
    let task = get(store, id)?;
    let dir = Path::new(&task.path);
    let conflicts = unresolved_conflicts(dir)?;
    if !conflicts.is_empty() {
        return Err(AppError::new(
            "conflicts",
            format!("the merge from {} still has conflicts in {}", task.base_ref, conflicts.join(", ")),
        ));
    }
    git::run(dir, &["add", "-A"])?;
    let unchanged = git::run_opt(dir, &["diff", "--cached", "--quiet"])?.is_some();
    if unchanged {
        return Ok(None);
    }
    let round = task.rounds + 1;
    let message = format!("Round {round}: {}", task.title);
    let mut args = git_identity_args(dir);
    args.extend(hooks_off(is_fork(store, id)?));
    args.extend(["commit", "--no-verify", "--quiet", "-m", &message]);
    git::run(dir, &args)?;
    let sha = git::run_trim(dir, &["rev-parse", "HEAD"])?;
    store.conn()?.execute(
        "INSERT INTO task_rounds (task_id, round, commit_sha, created_at) VALUES (?1, ?2, ?3, ?4)",
        params![id, round, sha, now()],
    )?;
    Ok(Some(TaskRound { round, commit_sha: sha }))
}

fn commit_own_round(store: &Store, id: &str) -> Result<Option<TaskRound>> {
    let before = get(store, id)?;
    let Some(round) = commit_round(store, id)? else {
        return Ok(None);
    };
    let conn = store.conn()?;
    conn.execute(
        "UPDATE task_rounds SET reviewed_at = ?3 WHERE task_id = ?1 AND round = ?2",
        params![id, round.round, now()],
    )?;
    if before.reviewed_round == before.rounds {
        conn.execute("UPDATE tasks SET reviewed_head = ?2 WHERE id = ?1", params![id, round.commit_sha])?;
    }
    Ok(Some(round))
}

fn canonical(path: &Path) -> Option<PathBuf> {
    path.canonicalize().ok()
}

/// Archiving removes the folder only when every check holds: Diffity created it, it sits under the worktrees root,
/// and git lists it as a worktree of the task's repository.
fn removable(task: &Task, root: &Path) -> Result<()> {
    if !task.owned {
        return Err(AppError::invalid("Diffity didn't create this folder, so it won't remove it"));
    }
    let dir = Path::new(&task.path);
    let (Some(dir), Some(root)) = (canonical(dir), canonical(root)) else {
        return Ok(());
    };
    if !dir.starts_with(&root) || dir == root {
        return Err(AppError::invalid(format!("{} is outside {}", dir.display(), root.display())));
    }
    let listed = git::list_worktrees(Path::new(&task.repo_path))?
        .iter()
        .any(|tree| !tree.is_main && canonical(Path::new(&tree.path)).is_some_and(|p| p == dir));
    if !listed {
        return Err(AppError::invalid(format!("git doesn't list {} as a worktree", dir.display())));
    }
    Ok(())
}

/// Removes the task's folder and keeps its branch, rounds and comments. A folder that is already gone just marks the
/// task archived.
pub fn archive(store: &Store, root: &Path, id: &str, force: bool) -> Result<Task> {
    let task = get(store, id)?;
    if task.archived_at.is_some() {
        return Ok(task);
    }
    let repo = Path::new(&task.repo_path);
    if task.owned && Path::new(&task.path).exists() {
        removable(&task, root)?;
        if task.kind == TaskKind::Pr && !force {
            if let Some(unsaved) = unsaved_pr_work(store, &task)? {
                return Err(AppError::new("unsaved", unsaved));
            }
        }
        let status = base_status(store, id)?;
        if status.merging {
            return Err(AppError::invalid(format!(
                "a merge from {} is still open in the task. Finish or abort it before archiving",
                task.base_ref
            )));
        }
        if status.dirty {
            commit_round(store, id)?;
        }
        if let Some(command) = config(repo).archive.filter(|c| !c.trim().is_empty() && task.kind == TaskKind::Task) {
            if let Err(e) = run_shell(Path::new(&task.path), &command, |_| {}) {
                tracing::warn!("task: archive command failed: {}", e.message);
            }
        }
        git::run(repo, &["worktree", "remove", "--force", &task.path])?;
    }
    if task.owned {
        let _ = git::run(repo, &["worktree", "prune"]);
    }
    store
        .conn()?
        .execute("UPDATE tasks SET archived_at = ?2, updated_at = ?2 WHERE id = ?1", params![id, now()])?;
    get(store, id)
}

/// Brings an archived task back: recreates its folder from the branch.
pub fn restore(store: &Store, id: &str) -> Result<Task> {
    let task = get(store, id)?;
    if task.archived_at.is_none() && !task.missing {
        return Ok(task);
    }
    let repo = Path::new(&task.repo_path);
    if !branch_exists(repo, &task.branch) {
        return Err(AppError::not_found(format!("the branch {} no longer exists", task.branch)));
    }
    if Path::new(&task.path).exists() {
        return Err(AppError::invalid(format!("{} already exists", task.path)));
    }
    let _ = git::run(repo, &["worktree", "prune"]);
    let fork = is_fork(store, id)?;
    if task.kind == TaskKind::Pr {
        branch_in_use(repo, &task.branch)?;
    }
    let mut args = hooks_off(fork);
    args.extend(["worktree", "add", &task.path, &task.branch]);
    git::run(repo, &args)?;
    if task.kind == TaskKind::Task {
        copy_into(repo, Path::new(&task.path), &env_files(repo));
    }
    store.conn()?.execute(
        "UPDATE tasks SET archived_at = NULL, state = ?2, updated_at = ?3 WHERE id = ?1",
        params![id, TaskState::Idle.as_str(), now()],
    )?;
    get(store, id)
}

/// Runs `command` with the user's shell in `dir`, passing each output line (stdout and stderr) to `on_line`.
/// Fails with the last lines of output when it exits non-zero.
pub fn run_shell(dir: &Path, command: &str, mut on_line: impl FnMut(&str)) -> Result<()> {
    use std::io::{BufRead, BufReader};
    use std::process::Stdio;
    let shell = std::env::var("SHELL").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "/bin/sh".into());
    let mut child = crate::host_process::command(shell)
        .arg("-c")
        .arg(format!("exec 2>&1\n{command}"))
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| AppError::io(format!("could not run `{command}`: {e}")))?;
    let mut tail: std::collections::VecDeque<String> = std::collections::VecDeque::new();
    if let Some(out) = child.stdout.take() {
        for line in BufReader::new(out).lines().map_while(|l| l.ok()) {
            on_line(&line);
            tail.push_back(line);
            if tail.len() > 20 {
                tail.pop_front();
            }
        }
    }
    let status = child.wait().map_err(|e| AppError::io(format!("`{command}` did not finish: {e}")))?;
    if status.success() {
        return Ok(());
    }
    let lines = tail.into_iter().collect::<Vec<_>>().join("\n");
    Err(AppError::new("setup_failed", format!("`{command}` exited with {status}\n{lines}")))
}

/// Commits ahead of and behind the base branch.
#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct BaseStatus {
    pub ahead: i64,
    pub behind: i64,
    /// The task folder has changes no round has committed yet (the agent is working, or you edited by hand).
    pub dirty: bool,
    /// A merge from the base is waiting for its conflicts to be resolved.
    pub merging: bool,
}

pub fn base_status(store: &Store, id: &str) -> Result<BaseStatus> {
    let task = get(store, id)?;
    let dir = Path::new(&task.path);
    let counts = git::run_trim(dir, &["rev-list", "--left-right", "--count", &format!("HEAD...{}", task.base_ref)])?;
    let mut parts = counts.split_whitespace().map(|n| n.parse::<i64>().unwrap_or(0));
    let ahead = parts.next().unwrap_or(0);
    let behind = parts.next().unwrap_or(0);
    let dirty = !git::run(dir, &["status", "--porcelain"])?.trim().is_empty();
    let merging = git::run_opt(dir, &["rev-parse", "--verify", "--quiet", "MERGE_HEAD"])?.is_some();
    Ok(BaseStatus { ahead, behind, dirty, merging })
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct BaseUpdate {
    /// Files left with conflict markers; empty when the merge went through.
    pub conflicts: Vec<String>,
}

/// Merges the base branch into the task branch. A clean merge is committed right away; on conflicts the merge
/// stays open for the agent (or you) to resolve, and the next round's commit concludes it.
pub fn update_from_base(store: &Store, id: &str) -> Result<BaseUpdate> {
    let task = get(store, id)?;
    not_a_pr(&task)?;
    let dir = Path::new(&task.path);
    let status = base_status(store, id)?;
    if status.merging {
        return Err(AppError::invalid("a merge from the base is already waiting for its conflicts to be resolved"));
    }
    if status.dirty {
        commit_round(store, id)?;
    }
    let mut args = git_identity_args(dir);
    args.extend(["merge", "--no-edit", "--no-verify", &task.base_ref]);
    if git::run(dir, &args).is_ok() {
        if task.reviewed_round == task.rounds {
            let head = git::run_trim(dir, &["rev-parse", "HEAD"])?;
            store.conn()?.execute("UPDATE tasks SET reviewed_head = ?2 WHERE id = ?1", params![id, head])?;
        }
        return Ok(BaseUpdate { conflicts: Vec::new() });
    }
    let conflicts: Vec<String> = git::run(dir, &["diff", "--name-only", "--diff-filter=U"])?
        .lines()
        .map(str::to_string)
        .filter(|l| !l.is_empty())
        .collect();
    if conflicts.is_empty() {
        let _ = git::run(dir, &["merge", "--abort"]);
        return Err(AppError::git_failed(format!("could not merge {} into the task", task.base_ref)));
    }
    Ok(BaseUpdate { conflicts })
}

/// Turns the task's rounds into one commit on top of where it split from the base, running your commit hooks.
/// On failure (a hook said no) the rounds are put back as they were.
pub fn squash(store: &Store, id: &str, message: &str) -> Result<String> {
    squash_onto(store, id, None, message)
}

/// Like `squash`, but only the rounds after `onto` (what the pull request already has), so the result can be pushed
/// on top of it without force.
pub fn squash_onto(store: &Store, id: &str, onto: Option<&str>, message: &str) -> Result<String> {
    let task = get(store, id)?;
    not_a_pr(&task)?;
    let dir = Path::new(&task.path);
    let status = base_status(store, id)?;
    if status.merging {
        return Err(AppError::invalid("resolve the merge conflicts before shipping"));
    }
    if status.dirty {
        commit_round(store, id)?;
    }
    let head = git::run_trim(dir, &["rev-parse", "HEAD"])?;
    let fork = match onto {
        Some(sha) => sha.to_string(),
        None => git::merge_base(dir, &task.base_ref, "HEAD")?.ok_or_else(|| AppError::invalid("the task shares no history with its base"))?,
    };
    if fork == head {
        return Err(AppError::invalid(if onto.is_some() { "no new rounds since the last push" } else { "the task has no changes to ship" }));
    }
    git::run(dir, &["reset", "--soft", &fork])?;
    let mut args = git_identity_args(dir);
    args.extend(["commit", "--quiet", "-m", message]);
    if let Err(e) = git::run(dir, &args) {
        let _ = git::run(dir, &["reset", "--soft", &head]);
        return Err(e);
    }
    git::run_trim(dir, &["rev-parse", "HEAD"])
}

/// Squash-merges the task into the base branch in your checkout, which must have the base checked out and no
/// uncommitted changes.
pub fn merge_locally(store: &Store, id: &str, message: &str) -> Result<Task> {
    let task = get(store, id)?;
    not_a_pr(&task)?;
    let main = Path::new(&task.repo_path);
    let current = git::current_branch(main)?;
    if current.as_deref() != Some(task.base_ref.as_str()) {
        return Err(AppError::invalid(format!(
            "your checkout is on {}, not {}. Switch it to {} first",
            current.unwrap_or_else(|| "a detached HEAD".into()),
            task.base_ref,
            task.base_ref
        )));
    }
    if !git::run(main, &["status", "--porcelain", "--untracked-files=no"])?.trim().is_empty() {
        return Err(AppError::invalid("your checkout has uncommitted changes. Commit or stash them first"));
    }
    let status = base_status(store, id)?;
    if status.merging {
        return Err(AppError::invalid("resolve the merge conflicts before shipping"));
    }
    if status.dirty {
        commit_round(store, id)?;
    }
    let before = git::run_trim(main, &["rev-parse", "HEAD"])?;
    // The checkout was clean, so going back to `before` loses nothing; `reset --merge` alone fails when a hook edited files.
    let undo = || {
        if git::run(main, &["reset", "--merge"]).is_err() {
            let _ = git::run(main, &["reset", "--hard", &before]);
        }
    };
    if let Err(e) = git::run(main, &["merge", "--squash", &task.branch]) {
        undo();
        return Err(e);
    }
    let mut args = git_identity_args(main);
    args.extend(["commit", "--quiet", "-m", message]);
    if let Err(e) = git::run(main, &args) {
        undo();
        return Err(e);
    }
    set_merged(store, id)
}

pub fn not_a_pr(task: &Task) -> Result<()> {
    if task.kind == TaskKind::Pr {
        return Err(AppError::invalid("this is a pull request's worktree: push your changes to the pull request instead"));
    }
    Ok(())
}

fn hooks_off(fork: bool) -> Vec<&'static str> {
    if fork {
        return vec!["-c", "core.hooksPath=/dev/null"];
    }
    Vec::new()
}

fn is_fork(store: &Store, id: &str) -> Result<bool> {
    let fork: Option<i64> = store
        .conn()?
        .query_row("SELECT cross_repo FROM tasks WHERE id = ?1 AND kind = 'pr'", [id], |r| r.get(0))
        .optional()?;
    Ok(fork.is_some_and(|f| f != 0))
}

pub fn pr_fork_at(store: &Store, path: &str) -> Result<Option<bool>> {
    let fork: Option<i64> = store
        .conn()?
        .query_row(
            "SELECT cross_repo FROM tasks WHERE path = ?1 AND kind = 'pr' AND archived_at IS NULL",
            [path],
            |r| r.get(0),
        )
        .optional()?;
    Ok(fork.map(|f| f != 0))
}

#[derive(Clone, Debug)]
pub struct PrSource {
    pub repo_path: String,
    pub number: i64,
    pub title: String,
    pub url: String,
    pub base_ref: String,
    pub branch: String,
    pub head_ref: String,
    pub head_repo: Option<String>,
    pub head_remote: Option<String>,
    pub head_url: Option<String>,
    pub cross_repo: bool,
    pub maintainer_can_modify: bool,
    pub head_sha: String,
    pub track: Option<String>,
}

pub fn find_pr_task(store: &Store, repo_path: &str, number: i64) -> Result<Option<Task>> {
    let conn = store.conn()?;
    Ok(conn
        .query_row(
            &format!("{SELECT} WHERE t.kind = 'pr' AND t.repo_path = ?1 AND t.pr_number = ?2 ORDER BY t.archived_at IS NOT NULL, t.created_at DESC LIMIT 1"),
            params![repo_path, number],
            from_row,
        )
        .optional()?)
}

fn branch_in_use(repo: &Path, branch: &str) -> Result<()> {
    let Some(tree) = git::list_worktrees(repo)?.into_iter().find(|tree| tree.branch.as_deref() == Some(branch)) else {
        return Ok(());
    };
    if tree.is_main {
        return Err(AppError::new("checked_out_here", format!("{branch} is checked out in your main checkout. Switch it to another branch first")));
    }
    Err(AppError::new("in_worktree", tree.path))
}

fn is_ancestor(dir: &Path, ancestor: &str, descendant: &str) -> Result<bool> {
    Ok(git::run_opt(dir, &["merge-base", "--is-ancestor", ancestor, descendant])?.is_some())
}

pub fn open_pr(store: &Store, root: &Path, src: &PrSource) -> Result<Task> {
    let repo = Path::new(&src.repo_path);
    let _ = git::run(repo, &["worktree", "prune"]);
    branch_in_use(repo, &src.branch)?;
    let local = format!("refs/heads/{}", src.branch);
    match git::verify_commit(repo, &local)? {
        Some(current) => {
            if current != src.head_sha && is_ancestor(repo, &current, &src.head_sha)? {
                git::run(repo, &["update-ref", &local, &src.head_sha, &current])?;
            }
        }
        None => match &src.track {
            Some(track) => {
                git::run(repo, &["branch", "--track", &src.branch, track])?;
            }
            None => {
                git::run(repo, &["branch", &src.branch, &src.head_sha])?;
            }
        },
    }
    let key = format!("branch.{}.{PR_BRANCH_CONFIG}", src.branch);
    git::run(repo, &["config", &key, &src.number.to_string()])?;
    let repo_name = repo.file_name().and_then(|n| n.to_str()).unwrap_or("repo");
    let parent = root.join(repo_name);
    std::fs::create_dir_all(&parent).map_err(|e| AppError::io(format!("could not create {}: {e}", parent.display())))?;
    let parent = parent.canonicalize().unwrap_or(parent);
    let dir = unique_dir(store, &parent, &format!("pr-{}-{}", src.number, slugify(&src.title)))?;
    let dir_str = dir.to_string_lossy().into_owned();
    let mut args = hooks_off(src.cross_repo);
    args.extend(["worktree", "add", &dir_str, &src.branch]);
    git::run(repo, &args)?;
    let path = git::run_trim(&dir, &["rev-parse", "--show-toplevel"]).unwrap_or(dir_str);
    let base_sha = git::merge_base(repo, &src.base_ref, &src.branch)?.unwrap_or_else(|| src.head_sha.clone());
    let id = new_id();
    let at = now();
    store.conn()?.execute(
        "INSERT INTO tasks (id, repo_path, path, branch, base_ref, base_sha, title, prompt, agent_id, state, owned, pr_number, pr_url,
           kind, head_remote, head_url, head_repo, head_ref, cross_repo, maintainer_can_modify, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, '', 'claude', ?8, 1, ?9, ?10, 'pr', ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?17)",
        params![
            id,
            src.repo_path,
            path,
            src.branch,
            src.base_ref,
            base_sha,
            src.title,
            TaskState::Idle.as_str(),
            src.number,
            src.url,
            src.head_remote,
            src.head_url,
            src.head_repo,
            src.head_ref,
            src.cross_repo,
            src.maintainer_can_modify,
            at
        ],
    )?;
    get(store, &id)
}

struct PrTarget {
    number: i64,
    head_remote: Option<String>,
    head_url: Option<String>,
    head_repo: Option<String>,
    head_ref: String,
    cross_repo: bool,
    maintainer_can_modify: bool,
}

impl PrTarget {
    fn tip_ref(&self) -> String {
        match &self.head_remote {
            Some(remote) => format!("refs/remotes/{remote}/{}", self.head_ref),
            None => format!("refs/diffity/pr-head/{}", self.number),
        }
    }

    fn source(&self) -> Option<&str> {
        self.head_remote.as_deref().or(self.head_url.as_deref())
    }

    fn push_to(&self) -> Option<&str> {
        self.head_remote.as_deref().or(self.head_url.as_deref().filter(|_| self.maintainer_can_modify))
    }

    fn label(&self) -> String {
        match self.head_repo.as_deref().and_then(|repo| repo.split('/').next()) {
            Some(owner) => format!("{owner}:{}", self.head_ref),
            None => self.head_ref.clone(),
        }
    }

    fn push_target(&self) -> String {
        match (&self.head_remote, &self.head_repo) {
            (Some(remote), _) => format!("{remote}/{}", self.head_ref),
            (None, Some(repo)) => format!("{repo}:{}", self.head_ref),
            (None, None) => self.head_ref.clone(),
        }
    }

    fn blocker(&self, exists: bool) -> Option<AppError> {
        if !exists {
            return Some(AppError::invalid("This branch was deleted on GitHub."));
        }
        if self.push_to().is_none() {
            return Some(AppError::new("no_push_access", "The author doesn't allow edits from maintainers, so your changes stay local."));
        }
        None
    }
}

fn pr_target(store: &Store, id: &str) -> Result<PrTarget> {
    let target = store
        .conn()?
        .query_row(
            "SELECT pr_number, head_remote, head_url, head_repo, head_ref, cross_repo, maintainer_can_modify FROM tasks
             WHERE id = ?1 AND kind = 'pr'",
            [id],
            |r| {
                Ok(PrTarget {
                    number: r.get::<_, Option<i64>>(0)?.unwrap_or_default(),
                    head_remote: r.get(1)?,
                    head_url: r.get(2)?,
                    head_repo: r.get(3)?,
                    head_ref: r.get::<_, Option<String>>(4)?.unwrap_or_default(),
                    cross_repo: r.get::<_, i64>(5)? != 0,
                    maintainer_can_modify: r.get::<_, i64>(6)? != 0,
                })
            },
        )
        .optional()?;
    target.ok_or_else(|| AppError::invalid("this task isn't a pull request"))
}

fn fetch_tip(dir: &Path, target: &PrTarget) -> Result<Option<String>> {
    let Some(source) = target.source() else {
        return Ok(None);
    };
    let tip = target.tip_ref();
    let refspec = format!("+refs/heads/{}:{tip}", target.head_ref);
    let mut args = hooks_off(target.cross_repo);
    args.extend(["fetch", "--quiet", "--no-tags", source, &refspec]);
    match git::run(dir, &args) {
        Ok(_) => Ok(Some(git::run_trim(dir, &["rev-parse", "--verify", &tip])?)),
        Err(e) if e.message.contains("couldn't find remote ref") => Ok(None),
        Err(e) => Err(e),
    }
}

fn ahead_behind(dir: &Path, tip: &str) -> Result<(u32, u32)> {
    let counts = git::run_trim(dir, &["rev-list", "--left-right", "--count", &format!("HEAD...{tip}")])?;
    let mut parts = counts.split_whitespace().map(|n| n.parse::<u32>().unwrap_or(0));
    Ok((parts.next().unwrap_or(0), parts.next().unwrap_or(0)))
}

fn merging(dir: &Path) -> Result<bool> {
    Ok(git::run_opt(dir, &["rev-parse", "--verify", "--quiet", "MERGE_HEAD"])?.is_some())
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct PrWorktreeStatus {
    pub unpushed: u32,
    pub dirty: bool,
    pub behind: u32,
    pub can_push: bool,
    pub reason: Option<String>,
    pub head_label: String,
    pub local_branch: String,
    pub push_target: String,
    pub merging: bool,
    pub conflicts: Vec<String>,
    pub ended: Option<String>,
    pub offline: bool,
    pub fork: bool,
}

fn local_tip(dir: &Path, target: &PrTarget) -> Result<Option<String>> {
    git::verify_commit(dir, &target.tip_ref())
}

fn pr_ended(store: &Store, task: &Task) -> Result<Option<String>> {
    if task.merged_at.is_none() {
        return Ok(None);
    }
    let ended: Option<String> = store.conn()?.query_row("SELECT ended FROM tasks WHERE id = ?1", [&task.id], |r| r.get(0))?;
    Ok(Some(ended.unwrap_or_else(|| "merged".into())))
}

pub fn pr_status(store: &Store, id: &str) -> Result<PrWorktreeStatus> {
    let task = get(store, id)?;
    let target = pr_target(store, id)?;
    let dir = Path::new(&task.path);
    let (tip, offline) = match fetch_tip(dir, &target) {
        Ok(tip) => (tip, false),
        Err(e) => {
            tracing::warn!("PR worktree: could not fetch {}: {}", target.label(), e.message);
            (local_tip(dir, &target)?, true)
        }
    };
    let dirty = !git::run(dir, &["status", "--porcelain"])?.trim().is_empty();
    let (unpushed, behind) = match &tip {
        Some(tip) => ahead_behind(dir, tip)?,
        None => (0, 0),
    };
    let blocker = target.blocker(tip.is_some() || offline);
    Ok(PrWorktreeStatus {
        unpushed,
        dirty,
        behind,
        can_push: blocker.is_none(),
        reason: blocker.map(|e| e.message),
        head_label: target.label(),
        local_branch: task.branch.clone(),
        push_target: target.push_target(),
        merging: merging(dir)?,
        conflicts: unresolved_conflicts(dir)?,
        ended: pr_ended(store, &task)?,
        offline,
        fork: target.cross_repo,
    })
}

fn unsaved_pr_work(store: &Store, task: &Task) -> Result<Option<String>> {
    let target = pr_target(store, &task.id)?;
    let dir = Path::new(&task.path);
    let dirty = !git::run(dir, &["status", "--porcelain"])?.trim().is_empty();
    let unpushed = match local_tip(dir, &target)? {
        Some(tip) => ahead_behind(dir, &tip)?.0,
        None => git::run_trim(dir, &["rev-list", "--count", "HEAD", "--not", "--remotes"])?.parse::<u32>().unwrap_or(0),
    };
    let mut parts = Vec::new();
    if unpushed > 0 {
        parts.push(format!("{unpushed} unpushed commit{}", if unpushed == 1 { "" } else { "s" }));
    }
    if dirty {
        parts.push("uncommitted edits".to_string());
    }
    if parts.is_empty() {
        return Ok(None);
    }
    Ok(Some(parts.join(" and ")))
}

fn push_failure(e: AppError, label: &str) -> AppError {
    let text = e.message.to_ascii_lowercase();
    if ["[rejected]", "non-fast-forward", "fetch first"].iter().any(|s| text.contains(s)) {
        return AppError::new("behind", format!("{label} has new commits. Pull them first, then push again"));
    }
    if ["permission", "denied", "403", "not allowed", "could not read username", "authentication failed"].iter().any(|s| text.contains(s)) {
        return AppError::new("no_push_access", format!("You don't have permission to push to {label}"));
    }
    e
}

pub fn push_pr(store: &Store, id: &str, message: &str) -> Result<u32> {
    let message = message.trim();
    if message.is_empty() {
        return Err(AppError::invalid("a commit needs a message"));
    }
    let task = get(store, id)?;
    let target = pr_target(store, id)?;
    let dir = Path::new(&task.path);
    if merging(dir)? {
        return Err(AppError::new("merging", "Finish or abort the pull before pushing"));
    }
    let tip = fetch_tip(dir, &target)?;
    if let Some(blocker) = target.blocker(tip.is_some()) {
        return Err(blocker);
    }
    let (Some(tip), Some(dest)) = (tip, target.push_to()) else {
        return Err(AppError::invalid("nowhere to push"));
    };
    let label = target.label();
    if !is_ancestor(dir, &tip, "HEAD")? {
        return Err(AppError::new("behind", format!("{label} has commits you don't have yet. Pull them first")));
    }
    commit_own_round(store, id)?;
    let head = git::run_trim(dir, &["rev-parse", "HEAD"])?;
    if head == tip {
        return Ok(0);
    }
    let count = git::run_trim(dir, &["rev-list", "--count", &format!("{tip}..HEAD")])?.parse::<u32>().unwrap_or(0);
    let hooks = hooks_off(target.cross_repo);
    git::run(dir, &["reset", "--soft", &tip])?;
    let mut args = git_identity_args(dir);
    args.extend(hooks.iter().copied());
    args.extend(["commit", "--quiet", "-m", message]);
    if let Err(e) = git::run(dir, &args) {
        let _ = git::run(dir, &["reset", "--soft", &head]);
        return Err(e);
    }
    let squashed = git::run_trim(dir, &["rev-parse", "HEAD"])?;
    let refspec = match &target.head_remote {
        Some(_) => format!("{}:refs/heads/{}", task.branch, target.head_ref),
        None => format!("HEAD:refs/heads/{}", target.head_ref),
    };
    let mut args = hooks.clone();
    args.extend(["push", "--quiet", dest, &refspec]);
    if let Err(e) = git::run(dir, &args) {
        if git::run_trim(dir, &["rev-parse", "HEAD"]).ok().as_deref() == Some(squashed.as_str()) {
            let _ = git::run(dir, &["reset", "--soft", &head]);
        }
        return Err(push_failure(e, &label));
    }
    git::run(dir, &["update-ref", &target.tip_ref(), &squashed])?;
    let pushed = get(store, id)?;
    if pushed.reviewed_round == pushed.rounds {
        store.conn()?.execute("UPDATE tasks SET reviewed_head = ?2 WHERE id = ?1", params![id, squashed])?;
    }
    Ok(count)
}

fn pull_conflict(target: &PrTarget, files: &[String]) -> AppError {
    AppError::new(
        "conflict",
        format!("the new commits on {} conflict with your changes in {}. Resolve them, or abort the pull", target.label(), files.join(", ")),
    )
}

pub fn pull_pr(store: &Store, id: &str) -> Result<()> {
    let task = get(store, id)?;
    let target = pr_target(store, id)?;
    let dir = Path::new(&task.path);
    if merging(dir)? {
        let conflicts = unresolved_conflicts(dir)?;
        if !conflicts.is_empty() {
            return Err(pull_conflict(&target, &conflicts));
        }
        commit_own_round(store, id)?;
        if merging(dir)? {
            let mut args = git_identity_args(dir);
            args.extend(hooks_off(target.cross_repo));
            args.extend(["commit", "--no-edit", "--no-verify", "--quiet"]);
            git::run(dir, &args)?;
        }
    }
    let Some(tip) = fetch_tip(dir, &target)? else {
        return Err(AppError::invalid("This branch was deleted on GitHub."));
    };
    if is_ancestor(dir, &tip, "HEAD")? {
        return Ok(());
    }
    commit_own_round(store, id)?;
    let hooks = hooks_off(target.cross_repo);
    if is_ancestor(dir, "HEAD", &tip)? {
        let mut args = hooks.clone();
        args.extend(["merge", "--ff-only", "--quiet", &tip]);
        git::run(dir, &args)?;
        return Ok(());
    }
    let mut args = git_identity_args(dir);
    args.extend(hooks.iter().copied());
    args.extend(["merge", "--no-edit", "--no-verify", "--quiet", &tip]);
    let Err(e) = git::run(dir, &args) else {
        return Ok(());
    };
    let conflicts: Vec<String> = git::run(dir, &["diff", "--name-only", "--diff-filter=U"])?
        .lines()
        .map(str::to_string)
        .filter(|l| !l.is_empty())
        .collect();
    if conflicts.is_empty() {
        if merging(dir)? {
            let _ = git::run(dir, &["merge", "--abort"]);
        }
        return Err(e);
    }
    Err(pull_conflict(&target, &conflicts))
}

pub fn abort_pr_pull(store: &Store, id: &str) -> Result<()> {
    let task = get(store, id)?;
    pr_target(store, id)?;
    let dir = Path::new(&task.path);
    if !merging(dir)? {
        return Ok(());
    }
    git::run(dir, &["merge", "--abort"])?;
    Ok(())
}

pub fn reopen_pr(store: &Store, id: &str) -> Result<Task> {
    let task = restore(store, id)?;
    if let Err(e) = catch_up_pr(store, id) {
        tracing::warn!("PR worktree: could not fast-forward {}: {}", task.branch, e.message);
    }
    get(store, id)
}

fn catch_up_pr(store: &Store, id: &str) -> Result<()> {
    let task = get(store, id)?;
    let target = pr_target(store, id)?;
    let dir = Path::new(&task.path);
    if merging(dir)? {
        return Ok(());
    }
    let Some(tip) = fetch_tip(dir, &target)? else {
        return Ok(());
    };
    let head = git::run_trim(dir, &["rev-parse", "HEAD"])?;
    if head == tip || !is_ancestor(dir, &head, &tip)? {
        return Ok(());
    }
    let mut args = hooks_off(target.cross_repo);
    args.extend(["merge", "--ff-only", "--quiet", &tip]);
    git::run(dir, &args)?;
    Ok(())
}

pub fn pr_patch(store: &Store, id: &str) -> Result<String> {
    let task = get(store, id)?;
    let target = pr_target(store, id)?;
    let dir = Path::new(&task.path);
    let from_tip = match local_tip(dir, &target)? {
        Some(tip) => git::merge_base(dir, &tip, "HEAD")?,
        None => None,
    };
    let base = match from_tip {
        Some(base) => base,
        None => git::merge_base(dir, &task.base_ref, "HEAD")?.ok_or_else(|| AppError::invalid("nothing to compare the worktree with"))?,
    };
    let mut patch = git::run(dir, &["diff", "--binary", &base])?;
    for file in git::untracked_files(dir)? {
        let out = git::run_with_codes(dir, &["diff", "--no-index", "--binary", "--", "/dev/null", &file], &[0, 1])?;
        patch.push_str(&String::from_utf8_lossy(&out));
    }
    Ok(patch)
}

/// Disk used by each active task folder, in bytes (`du`, so hardlinked package stores count once per folder).
pub fn disk_usage(store: &Store, repo_path: Option<&str>) -> Result<Vec<(String, u64)>> {
    let tasks = list(store, repo_path)?;
    Ok(tasks
        .into_iter()
        .filter(|task| Path::new(&task.path).is_dir())
        .map(|task| {
            let kb = crate::host_process::command("du")
                .args(["-sk", &task.path])
                .output()
                .ok()
                .and_then(|out| String::from_utf8_lossy(&out.stdout).split_whitespace().next().and_then(|n| n.parse::<u64>().ok()))
                .unwrap_or(0);
            (task.id, kb * 1024)
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn git_out(dir: &Path, args: &[&str]) -> String {
        let out = Command::new("git").args(args).current_dir(dir).output().unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    fn git_in(dir: &Path, args: &[&str]) {
        let status = Command::new("git").args(args).current_dir(dir).status().unwrap();
        assert!(status.success(), "git {args:?}");
    }

    fn repo() -> (tempfile::TempDir, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("demo");
        std::fs::create_dir_all(&repo).unwrap();
        git_in(&repo, &["init", "-q", "-b", "main"]);
        git_in(&repo, &["config", "user.email", "t@example.com"]);
        git_in(&repo, &["config", "user.name", "T"]);
        std::fs::write(repo.join("a.txt"), "one\n").unwrap();
        std::fs::write(repo.join(".gitignore"), ".env*\n!.env.example\n").unwrap();
        std::fs::write(repo.join(".env"), "SECRET=1\n").unwrap();
        std::fs::write(repo.join(".env.example"), "SECRET=\n").unwrap();
        git_in(&repo, &["add", "a.txt", ".gitignore", ".env.example"]);
        git_in(&repo, &["commit", "-q", "-m", "init"]);
        let repo = repo.canonicalize().unwrap();
        (tmp, repo)
    }

    fn new_task(repo: &Path, title: &str) -> NewTask {
        NewTask {
            repo_path: repo.to_string_lossy().into_owned(),
            title: title.into(),
            prompt: "do it".into(),
            agent_id: "claude".into(),
            base_ref: "main".into(),
            branch: None,
        }
    }

    #[test]
    fn slugify_keeps_six_words() {
        assert_eq!(slugify("Add a reset() to the vanilla store, please"), "add-a-reset-to-the-vanilla");
        assert_eq!(slugify("  !!  "), "task");
    }

    #[test]
    fn create_round_and_archive() {
        let (tmp, repo) = repo();
        let root = tmp.path().join("worktrees");
        let store = Store::open_in_memory().unwrap();
        let task = create(&store, &root, &new_task(&repo, "Add reset")).unwrap();
        assert_eq!(task.branch, "diffity/add-reset");
        assert_eq!(task.repo_path, repo.to_string_lossy());
        let dir = PathBuf::from(&task.path);
        assert!(dir.starts_with(root.canonicalize().unwrap()));
        assert!(dir.join(".env").exists(), "gitignored env file is copied");
        assert_eq!(list(&store, Some(&task.repo_path)).unwrap().len(), 1);
        assert!(find_by_path(&store, &task.path).unwrap().is_some());

        assert!(commit_round(&store, &task.id).unwrap().is_none(), "nothing changed");
        std::fs::write(dir.join("a.txt"), "two\n").unwrap();
        std::fs::write(dir.join("b.txt"), "new\n").unwrap();
        let round = commit_round(&store, &task.id).unwrap().unwrap();
        assert_eq!(round.round, 1);
        let task = get(&store, &task.id).unwrap();
        assert_eq!(task.rounds, 1);
        assert_eq!(task.last_round_sha.as_deref(), Some(round.commit_sha.as_str()));
        let log = git::run_trim(&dir, &["log", "-1", "--format=%s"]).unwrap();
        assert_eq!(log, "Round 1: Add reset");
        assert!(!git::run(&dir, &["show", "--name-only", "HEAD"]).unwrap().contains(".env\n"), ".env stays ignored");

        let second = create(&store, &root, &new_task(&repo, "Add reset")).unwrap();
        assert_eq!(second.branch, "diffity/add-reset-2");
        assert_ne!(second.path, task.path);

        let archived = archive(&store, &root, &task.id, false).unwrap();
        assert!(archived.archived_at.is_some());
        assert!(!dir.exists());
        assert!(branch_exists(&repo, "diffity/add-reset"), "branch is kept");
        assert_eq!(list(&store, None).unwrap().len(), 1);

        let third = create(&store, &root, &new_task(&repo, "Add reset")).unwrap();
        assert_ne!(PathBuf::from(&third.path), dir, "an archived task keeps its folder name");
        assert_eq!(third.branch, "diffity/add-reset-3");
    }

    #[test]
    fn archive_refuses_folders_outside_the_root() {
        let (tmp, repo) = repo();
        let root = tmp.path().join("worktrees");
        let store = Store::open_in_memory().unwrap();
        let task = create(&store, &root, &new_task(&repo, "Outside")).unwrap();
        let elsewhere = tmp.path().join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        assert!(archive(&store, &elsewhere, &task.id, false).is_err());
        assert!(Path::new(&task.path).exists());
    }

    #[test]
    fn recent_repos_skip_task_folders() {
        let (tmp, repo) = repo();
        let root = tmp.path().join("worktrees");
        let store = Store::open_in_memory().unwrap();
        let task = create(&store, &root, &new_task(&repo, "Hidden")).unwrap();
        store.touch_repo(&task.repo_path, "demo").unwrap();
        store.touch_repo(&task.path, "hidden").unwrap();
        let recent: Vec<String> = store.recent_repos(10).unwrap().into_iter().map(|r| r.path).collect();
        assert_eq!(recent, vec![task.repo_path.clone()]);
    }

    fn commit_on_main(repo: &Path, file: &str, body: &str) {
        std::fs::write(repo.join(file), body).unwrap();
        git_in(repo, &["add", file]);
        git_in(repo, &["commit", "-q", "-m", file]);
    }

    #[test]
    fn reviewed_round_tracks_the_last_review() {
        let (tmp, repo) = repo();
        let store = Store::open_in_memory().unwrap();
        let task = create(&store, &tmp.path().join("w"), &new_task(&repo, "Rounds")).unwrap();
        let dir = PathBuf::from(&task.path);
        std::fs::write(dir.join("a.txt"), "r1\n").unwrap();
        let first = commit_round(&store, &task.id).unwrap().unwrap();
        mark_reviewed(&store, &task.id).unwrap();
        std::fs::write(dir.join("a.txt"), "r2\n").unwrap();
        commit_round(&store, &task.id).unwrap().unwrap();
        let task = get(&store, &task.id).unwrap();
        assert_eq!(task.rounds, 2);
        assert_eq!(task.reviewed_round, 1);
        assert_eq!(task.reviewed_sha.as_deref(), Some(first.commit_sha.as_str()));
    }

    #[test]
    fn config_copies_extra_files_and_suggests_setup() {
        let (tmp, repo) = repo();
        std::fs::create_dir_all(repo.join(".diffity")).unwrap();
        std::fs::create_dir_all(repo.join("config")).unwrap();
        std::fs::write(repo.join("config/dev.local.json"), "{}").unwrap();
        std::fs::write(repo.join("config/other.json"), "{}").unwrap();
        std::fs::write(repo.join("config/team.local.json"), "{}").unwrap();
        std::fs::write(repo.join(".gitignore"), ".env*\n!.env.example\nconfig/dev.local.json\n").unwrap();
        std::fs::write(repo.join(".env.local"), "X=1\n").unwrap();
        std::os::unix::fs::symlink("/etc", repo.join("config/linked.local.json")).unwrap();
        std::fs::write(repo.join("pnpm-lock.yaml"), "").unwrap();
        std::fs::write(repo.join(".diffity/workspace.json"), r#"{"copy": ["config/*.local.json", "../escape"], "archive": "true"}"#).unwrap();
        let cfg = config(&repo);
        assert!(cfg.from_file);
        assert_eq!(cfg.suggested_setup.as_deref(), Some("pnpm install"));
        assert_eq!(matching_files(&repo, "../escape"), Vec::<String>::new());
        let store = Store::open_in_memory().unwrap();
        let task = create(&store, &tmp.path().join("w"), &new_task(&repo, "Copy")).unwrap();
        assert!(Path::new(&task.path).join("config/dev.local.json").exists());
        assert!(!Path::new(&task.path).join("config/other.json").exists());
        assert!(!Path::new(&task.path).join("config/team.local.json").exists(), "files git doesn't ignore would be committed");
        assert!(!Path::new(&task.path).join("config/linked.local.json").exists(), "symlinks aren't followed");
        assert!(Path::new(&task.path).join(".env.local").exists());
    }

    #[test]
    fn archive_saves_uncommitted_work_as_a_round() {
        let (tmp, repo) = repo();
        let root = tmp.path().join("w");
        let store = Store::open_in_memory().unwrap();
        let task = create(&store, &root, &new_task(&repo, "Keep me")).unwrap();
        std::fs::write(Path::new(&task.path).join("a.txt"), "edited by hand\n").unwrap();
        archive(&store, &root, &task.id, false).unwrap();
        assert!(!Path::new(&task.path).exists());
        let saved = git_out(&repo, &["show", &format!("{}:a.txt", task.branch)]);
        assert_eq!(saved, "edited by hand\n");
    }

    #[test]
    fn a_round_refuses_conflict_markers() {
        let (tmp, repo) = repo();
        let store = Store::open_in_memory().unwrap();
        let task = create(&store, &tmp.path().join("w"), &new_task(&repo, "Clash")).unwrap();
        std::fs::write(Path::new(&task.path).join("a.txt"), "task\n").unwrap();
        commit_round(&store, &task.id).unwrap();
        std::fs::write(repo.join("a.txt"), "main\n").unwrap();
        git_in(&repo, &["commit", "-qam", "main"]);
        let update = update_from_base(&store, &task.id).unwrap();
        assert_eq!(update.conflicts, vec!["a.txt".to_string()]);
        assert!(commit_round(&store, &task.id).is_err(), "markers left in a.txt");
        assert!(archive(&store, &tmp.path().join("w"), &task.id, false).is_err(), "an open merge blocks archiving");
        std::fs::write(Path::new(&task.path).join("a.txt"), "both\n").unwrap();
        assert!(commit_round(&store, &task.id).unwrap().is_some(), "resolved files conclude the merge");
    }

    #[test]
    fn a_failed_local_merge_leaves_the_checkout_clean() {
        let (tmp, repo) = repo();
        let store = Store::open_in_memory().unwrap();
        let task = create(&store, &tmp.path().join("w"), &new_task(&repo, "Hooked")).unwrap();
        std::fs::write(Path::new(&task.path).join("a.txt"), "task\n").unwrap();
        commit_round(&store, &task.id).unwrap();
        let hook = repo.join(".git/hooks/pre-commit");
        std::fs::write(&hook, "#!/bin/sh\necho reformatted >> a.txt\nexit 1\n").unwrap();
        std::fs::set_permissions(&hook, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        assert!(merge_locally(&store, &task.id, "Hooked").is_err());
        assert_eq!(git_out(&repo, &["status", "--porcelain", "--untracked-files=no"]), "");
        assert_eq!(std::fs::read_to_string(repo.join("a.txt")).unwrap(), "one\n");
    }

    #[test]
    fn update_from_base_merges_or_reports_conflicts() {
        let (tmp, repo) = repo();
        let store = Store::open_in_memory().unwrap();
        let task = create(&store, &tmp.path().join("w"), &new_task(&repo, "Update")).unwrap();
        let dir = PathBuf::from(&task.path);
        commit_on_main(&repo, "main.txt", "main\n");
        assert_eq!(base_status(&store, &task.id).unwrap().behind, 1);
        assert!(update_from_base(&store, &task.id).unwrap().conflicts.is_empty());
        assert!(dir.join("main.txt").exists());
        assert_eq!(base_status(&store, &task.id).unwrap().behind, 0);

        std::fs::write(dir.join("a.txt"), "task\n").unwrap();
        commit_round(&store, &task.id).unwrap();
        commit_on_main(&repo, "a.txt", "main side\n");
        let update = update_from_base(&store, &task.id).unwrap();
        assert_eq!(update.conflicts, vec!["a.txt".to_string()]);
        assert!(base_status(&store, &task.id).unwrap().merging);
        assert!(squash(&store, &task.id, "x").is_err(), "can't ship mid-merge");
        std::fs::write(dir.join("a.txt"), "resolved\n").unwrap();
        commit_round(&store, &task.id).unwrap().unwrap();
        let status = base_status(&store, &task.id).unwrap();
        assert!(!status.merging && status.behind == 0);
    }

    #[test]
    fn squash_and_merge_locally() {
        let (tmp, repo) = repo();
        let store = Store::open_in_memory().unwrap();
        let task = create(&store, &tmp.path().join("w"), &new_task(&repo, "Ship")).unwrap();
        let dir = PathBuf::from(&task.path);
        assert!(squash(&store, &task.id, "nothing").is_err());
        std::fs::write(dir.join("a.txt"), "one\ntwo\n").unwrap();
        commit_round(&store, &task.id).unwrap();
        std::fs::write(dir.join("c.txt"), "c\n").unwrap();
        let sha = squash(&store, &task.id, "Ship it").unwrap();
        assert_eq!(git::run_trim(&dir, &["rev-list", "--count", "main..HEAD"]).unwrap(), "1");
        assert_eq!(git::run_trim(&dir, &["log", "-1", "--format=%s"]).unwrap(), "Ship it");
        assert_eq!(git::run_trim(&dir, &["rev-parse", "HEAD"]).unwrap(), sha);

        std::fs::write(repo.join("a.txt"), "dirty\n").unwrap();
        assert!(merge_locally(&store, &task.id, "Ship").is_err(), "dirty checkout is refused");
        git_in(&repo, &["checkout", "--", "a.txt"]);
        let merged = merge_locally(&store, &task.id, "Ship (#task)").unwrap();
        assert!(merged.merged_at.is_some());
        assert_eq!(git::run_trim(&repo, &["log", "-1", "--format=%s"]).unwrap(), "Ship (#task)");
        assert!(repo.join("c.txt").exists());
    }

    #[test]
    fn a_deleted_folder_is_missing_and_restores() {
        let (tmp, repo) = repo();
        let root = tmp.path().join("w");
        let store = Store::open_in_memory().unwrap();
        let task = create(&store, &root, &new_task(&repo, "Gone")).unwrap();
        std::fs::write(Path::new(&task.path).join("a.txt"), "kept\n").unwrap();
        commit_round(&store, &task.id).unwrap();
        std::fs::remove_dir_all(&task.path).unwrap();
        assert!(get(&store, &task.id).unwrap().missing);
        let back = restore(&store, &task.id).unwrap();
        assert!(!back.missing);
        assert_eq!(std::fs::read_to_string(Path::new(&task.path).join("a.txt")).unwrap(), "kept\n");
    }

    #[test]
    fn interrupted_tasks_are_marked_failed() {
        let (tmp, repo) = repo();
        let root = tmp.path().join("w");
        let store = Store::open_in_memory().unwrap();
        let working = create(&store, &root, &new_task(&repo, "Working")).unwrap();
        let ready = create(&store, &root, &new_task(&repo, "Ready")).unwrap();
        set_state(&store, &ready.id, TaskState::Ready).unwrap();
        assert_eq!(fail_interrupted(&store).unwrap(), 1);
        assert_eq!(get(&store, &working.id).unwrap().state, TaskState::Failed);
        assert_eq!(get(&store, &ready.id).unwrap().state, TaskState::Ready);
    }

    #[test]
    fn restore_brings_an_archived_task_back() {
        let (tmp, repo) = repo();
        let root = tmp.path().join("w");
        let store = Store::open_in_memory().unwrap();
        let task = create(&store, &root, &new_task(&repo, "Restore me")).unwrap();
        std::fs::write(Path::new(&task.path).join("a.txt"), "kept\n").unwrap();
        commit_round(&store, &task.id).unwrap();
        archive(&store, &root, &task.id, false).unwrap();
        assert_eq!(list_archived(&store, &task.repo_path).unwrap().len(), 1);
        let back = restore(&store, &task.id).unwrap();
        assert!(back.archived_at.is_none());
        assert_eq!(std::fs::read_to_string(Path::new(&task.path).join("a.txt")).unwrap(), "kept\n");
    }

    #[test]
    fn run_shell_reports_failures() {
        let tmp = tempfile::tempdir().unwrap();
        let mut lines = Vec::new();
        run_shell(tmp.path(), "echo hello", |l| lines.push(l.to_string())).unwrap();
        assert_eq!(lines, vec!["hello".to_string()]);
        let err = run_shell(tmp.path(), "echo broke; exit 3", |_| {}).unwrap_err();
        assert!(err.message.contains("broke"));
    }

    #[test]
    fn adopting_a_worktree_never_removes_it() {
        let (tmp, repo) = repo();
        let root = tmp.path().join("w");
        let mine = tmp.path().join("mine");
        git_in(&repo, &["worktree", "add", "-q", "-b", "feature/my-thing", mine.to_str().unwrap()]);
        let store = Store::open_in_memory().unwrap();
        let task = adopt(&store, mine.to_str().unwrap(), "main").unwrap();
        assert!(!task.owned);
        assert_eq!(task.branch, "feature/my-thing");
        assert_eq!(task.title, "my thing");
        assert!(adopt(&store, mine.to_str().unwrap(), "main").is_err(), "already a task");
        assert!(adopt(&store, repo.to_str().unwrap(), "main").is_err(), "main checkout");
        archive(&store, &root, &task.id, false).unwrap();
        assert!(mine.exists(), "your own folder stays");
        assert!(adopt(&store, mine.to_str().unwrap(), "main").is_ok(), "can be tracked again");
    }

    fn with_origin() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let (tmp, repo) = repo();
        let origin = tmp.path().join("origin.git");
        git_in(tmp.path(), &["init", "-q", "--bare", "-b", "main", origin.to_str().unwrap()]);
        git_in(&repo, &["remote", "add", "origin", origin.to_str().unwrap()]);
        git_in(&repo, &["push", "-q", "-u", "origin", "main"]);
        git_in(&repo, &["checkout", "-q", "-b", "feature"]);
        commit_on_main(&repo, "f.txt", "feature\n");
        git_in(&repo, &["push", "-q", "origin", "feature"]);
        git_in(&repo, &["checkout", "-q", "main"]);
        git_in(&repo, &["branch", "-q", "-D", "feature"]);
        (tmp, repo, origin)
    }

    fn pr_source(repo: &Path, number: i64) -> PrSource {
        git_in(repo, &["fetch", "-q", "origin", "+refs/heads/feature:refs/remotes/origin/feature"]);
        PrSource {
            repo_path: repo.to_string_lossy().into_owned(),
            number,
            title: "Add the feature".into(),
            url: format!("https://github.com/o/r/pull/{number}"),
            base_ref: "origin/main".into(),
            branch: "feature".into(),
            head_ref: "feature".into(),
            head_repo: Some("o/r".into()),
            head_remote: Some("origin".into()),
            head_url: None,
            cross_repo: false,
            maintainer_can_modify: false,
            head_sha: git_out(repo, &["rev-parse", "origin/feature"]).trim().to_string(),
            track: Some("origin/feature".into()),
        }
    }

    fn push_from_elsewhere(tmp: &Path, origin: &Path, file: &str, body: &str) {
        let other = tmp.join(format!("other-{file}"));
        git_in(tmp, &["clone", "-q", "-b", "feature", origin.to_str().unwrap(), other.to_str().unwrap()]);
        git_in(&other, &["config", "user.email", "o@example.com"]);
        git_in(&other, &["config", "user.name", "O"]);
        commit_on_main(&other, file, body);
        git_in(&other, &["push", "-q", "origin", "feature"]);
    }

    #[test]
    fn a_pr_worktree_leaves_the_main_checkout_alone() {
        let (tmp, repo, _origin) = with_origin();
        let store = Store::open_in_memory().unwrap();
        let task = open_pr(&store, &tmp.path().join("w"), &pr_source(&repo, 7)).unwrap();
        assert_eq!(task.kind, TaskKind::Pr);
        assert_eq!(task.branch, "feature");
        assert_eq!(task.pr_number, Some(7));
        assert!(task.path.ends_with("pr-7-add-the-feature"));
        assert!(Path::new(&task.path).join("f.txt").exists());
        assert!(!Path::new(&task.path).join(".env").exists(), "a PR worktree gets no env files");
        assert_eq!(task.state, TaskState::Idle);
        assert_eq!(git_out(&repo, &["symbolic-ref", "--short", "HEAD"]).trim(), "main");
        assert_eq!(git_out(&repo, &["status", "--porcelain"]), "");
        assert_eq!(git_out(&repo, &["config", "branch.feature.merge"]).trim(), "refs/heads/feature");
        assert_eq!(git_out(&repo, &["config", "branch.feature.diffityPr"]).trim(), "7");
        assert_eq!(find_pr_task(&store, &task.repo_path, 7).unwrap().unwrap().id, task.id);
        assert_eq!(pr_fork_at(&store, &task.path).unwrap(), Some(false));
        let status = pr_status(&store, &task.id).unwrap();
        assert!(status.can_push && status.reason.is_none());
        assert_eq!((status.unpushed, status.behind, status.dirty), (0, 0, false));
        assert_eq!(status.head_label, "o:feature");
        assert_eq!(status.local_branch, "feature");
        assert_eq!(status.push_target, "origin/feature");
        assert!(squash(&store, &task.id, "x").is_err());
        assert!(update_from_base(&store, &task.id).is_err());
        assert!(merge_locally(&store, &task.id, "x").is_err());
    }

    #[test]
    fn a_pr_branch_checked_out_elsewhere_is_refused() {
        let (tmp, repo, _origin) = with_origin();
        let store = Store::open_in_memory().unwrap();
        let source = pr_source(&repo, 7);
        git_in(&repo, &["checkout", "-q", "-b", "feature", "origin/feature"]);
        assert_eq!(open_pr(&store, &tmp.path().join("w"), &source).unwrap_err().code, "checked_out_here");
        git_in(&repo, &["checkout", "-q", "main"]);
        let mine = tmp.path().join("mine");
        git_in(&repo, &["worktree", "add", "-q", mine.to_str().unwrap(), "feature"]);
        let err = open_pr(&store, &tmp.path().join("w"), &source).unwrap_err();
        assert_eq!(err.code, "in_worktree");
        assert!(err.message.ends_with("mine"));
    }

    #[test]
    fn an_existing_pr_branch_is_reused_not_reset() {
        let (tmp, repo, origin) = with_origin();
        let store = Store::open_in_memory().unwrap();
        git_in(&repo, &["fetch", "-q", "origin", "+refs/heads/feature:refs/remotes/origin/feature"]);
        git_in(&repo, &["branch", "-q", "--track", "feature", "origin/feature"]);
        git_in(&repo, &["checkout", "-q", "feature"]);
        commit_on_main(&repo, "local.txt", "mine\n");
        git_in(&repo, &["checkout", "-q", "main"]);
        let local = git_out(&repo, &["rev-parse", "feature"]);
        push_from_elsewhere(tmp.path(), &origin, "theirs.txt", "theirs\n");
        let task = open_pr(&store, &tmp.path().join("w"), &pr_source(&repo, 7)).unwrap();
        assert_eq!(git_out(&repo, &["rev-parse", "feature"]), local, "diverged branch is left as it was");
        assert!(Path::new(&task.path).join("local.txt").exists());

        let (tmp, repo, origin) = with_origin();
        git_in(&repo, &["fetch", "-q", "origin", "+refs/heads/feature:refs/remotes/origin/feature"]);
        git_in(&repo, &["branch", "-q", "--track", "feature", "origin/feature"]);
        push_from_elsewhere(tmp.path(), &origin, "theirs.txt", "theirs\n");
        let source = pr_source(&repo, 7);
        let task = open_pr(&store, &tmp.path().join("w"), &source).unwrap();
        assert_eq!(git_out(&repo, &["rev-parse", "feature"]).trim(), source.head_sha, "a branch strictly behind fast-forwards");
        assert!(Path::new(&task.path).join("theirs.txt").exists());
    }

    #[test]
    fn push_squashes_rounds_and_never_forces() {
        let (tmp, repo, origin) = with_origin();
        let store = Store::open_in_memory().unwrap();
        let task = open_pr(&store, &tmp.path().join("w"), &pr_source(&repo, 7)).unwrap();
        let dir = PathBuf::from(&task.path);
        let before = git_out(&origin, &["rev-parse", "feature"]).trim().to_string();
        std::fs::write(dir.join("a.txt"), "r1\n").unwrap();
        commit_round(&store, &task.id).unwrap().unwrap();
        std::fs::write(dir.join("a.txt"), "r2\n").unwrap();
        commit_round(&store, &task.id).unwrap().unwrap();
        std::fs::write(dir.join("b.txt"), "dirty\n").unwrap();
        let status = pr_status(&store, &task.id).unwrap();
        assert_eq!((status.unpushed, status.dirty), (2, true));
        assert_eq!(push_pr(&store, &task.id, "Tidy the feature").unwrap(), 3);
        let pushed_task = get(&store, &task.id).unwrap();
        assert_eq!((pushed_task.rounds, pushed_task.reviewed_round), (3, 3), "the round push made from your edits is reviewed");
        let pushed = git_out(&origin, &["rev-parse", "feature"]).trim().to_string();
        assert_eq!(git_out(&origin, &["rev-parse", "feature~1"]).trim(), before);
        assert_eq!(git_out(&origin, &["log", "-1", "--format=%s", "feature"]).trim(), "Tidy the feature");
        assert_eq!(git_out(&dir, &["rev-parse", "HEAD"]).trim(), pushed);
        assert_eq!(git_out(&dir, &["rev-parse", "origin/feature"]).trim(), pushed);
        assert_eq!(push_pr(&store, &task.id, "Again").unwrap(), 0);

        push_from_elsewhere(tmp.path(), &origin, "theirs.txt", "theirs\n");
        let theirs = git_out(&origin, &["rev-parse", "feature"]);
        std::fs::write(dir.join("a.txt"), "r3\n").unwrap();
        assert_eq!(pr_status(&store, &task.id).unwrap().behind, 1);
        assert_eq!(push_pr(&store, &task.id, "Mine").unwrap_err().code, "behind");
        assert_eq!(git_out(&origin, &["rev-parse", "feature"]), theirs, "their commit is never overwritten");
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "r3\n");
    }

    #[test]
    fn pull_fast_forwards_or_reports_conflicts() {
        let (tmp, repo, origin) = with_origin();
        let store = Store::open_in_memory().unwrap();
        let task = open_pr(&store, &tmp.path().join("w"), &pr_source(&repo, 7)).unwrap();
        let dir = PathBuf::from(&task.path);
        push_from_elsewhere(tmp.path(), &origin, "theirs.txt", "theirs\n");
        pull_pr(&store, &task.id).unwrap();
        assert_eq!(git_out(&dir, &["rev-parse", "HEAD"]), git_out(&origin, &["rev-parse", "feature"]));

        push_from_elsewhere(tmp.path(), &origin, "a.txt", "theirs\n");
        std::fs::write(dir.join("a.txt"), "mine\n").unwrap();
        let before = get(&store, &task.id).unwrap().rounds;
        let err = pull_pr(&store, &task.id).unwrap_err();
        assert_eq!(err.code, "conflict");
        assert!(err.message.contains("a.txt"));
        let pulled = get(&store, &task.id).unwrap();
        assert_eq!(pulled.rounds, before + 1);
        assert_eq!(pulled.reviewed_round, pulled.rounds, "the round pull made from your edits is reviewed");
        assert!(merging(&dir).unwrap(), "the merge stays open");
        assert!(std::fs::read_to_string(dir.join("a.txt")).unwrap().contains("<<<<<<<"));
        let status = pr_status(&store, &task.id).unwrap();
        assert!(status.merging);
        assert_eq!(status.conflicts, vec!["a.txt".to_string()]);
        assert_eq!(push_pr(&store, &task.id, "x").unwrap_err().code, "merging");
        assert_eq!(pull_pr(&store, &task.id).unwrap_err().code, "conflict");
        abort_pr_pull(&store, &task.id).unwrap();
        assert!(!merging(&dir).unwrap());
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "mine\n");
        assert_eq!(git_out(&dir, &["status", "--porcelain"]), "");

        assert_eq!(pull_pr(&store, &task.id).unwrap_err().code, "conflict");
        std::fs::write(dir.join("a.txt"), "both\n").unwrap();
        assert!(pr_status(&store, &task.id).unwrap().conflicts.is_empty());
        pull_pr(&store, &task.id).unwrap();
        assert!(!merging(&dir).unwrap(), "pulling again concludes a resolved merge");
        assert_eq!(git_out(&dir, &["rev-list", "--count", "HEAD..origin/feature"]).trim(), "0");
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "both\n");
        git_in(&dir, &["reset", "-q", "--hard", "HEAD~1"]);

        push_from_elsewhere(tmp.path(), &origin, "c.txt", "c\n");
        git_in(&dir, &["reset", "-q", "--hard", "HEAD~1"]);
        std::fs::write(dir.join("d.txt"), "d\n").unwrap();
        commit_round(&store, &task.id).unwrap();
        pull_pr(&store, &task.id).unwrap();
        assert!(dir.join("c.txt").exists() && dir.join("d.txt").exists());
        assert_eq!(git_out(&dir, &["rev-list", "--count", "HEAD..origin/feature"]).trim(), "0");
    }

    #[test]
    fn a_fork_worktree_is_untrusted() {
        let (tmp, repo, _origin) = with_origin();
        let fork = tmp.path().join("fork.git");
        git_in(tmp.path(), &["clone", "-q", "--bare", tmp.path().join("origin.git").to_str().unwrap(), fork.to_str().unwrap()]);
        std::fs::create_dir_all(repo.join(".diffity")).unwrap();
        let marker = tmp.path().join("archived");
        std::fs::write(repo.join(".diffity/workspace.json"), format!(r#"{{"archive": "touch {}"}}"#, marker.display())).unwrap();
        let store = Store::open_in_memory().unwrap();
        let mut source = pr_source(&repo, 9);
        source.branch = "pr-9".into();
        source.track = None;
        source.head_remote = None;
        source.head_repo = Some("someone/r".into());
        source.head_url = Some(fork.to_string_lossy().into_owned());
        source.cross_repo = true;
        let task = open_pr(&store, &tmp.path().join("w"), &source).unwrap();
        let dir = PathBuf::from(&task.path);
        assert!(!dir.join(".env").exists(), "env files stay out of a fork");
        assert_eq!(pr_fork_at(&store, &task.path).unwrap(), Some(true));
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        assert!(runtime.block_on(crate::github::service::untrusted_checkout(&store, &task.path)));
        assert_eq!(git_out(&repo, &["config", "branch.pr-9.diffityPr"]).trim(), "9");
        let status = pr_status(&store, &task.id).unwrap();
        assert!(!status.can_push);
        assert_eq!(status.reason.as_deref(), Some("The author doesn't allow edits from maintainers, so your changes stay local."));
        assert_eq!(status.head_label, "someone:feature");
        assert_eq!(status.local_branch, "pr-9");
        assert_eq!(status.push_target, "someone/r:feature");
        std::fs::write(dir.join("a.txt"), "edit\n").unwrap();
        assert_eq!(push_pr(&store, &task.id, "Fix").unwrap_err().code, "no_push_access");

        store.conn().unwrap().execute("UPDATE tasks SET maintainer_can_modify = 1 WHERE id = ?1", [&task.id]).unwrap();
        assert_eq!(push_pr(&store, &task.id, "Fix").unwrap(), 1);
        assert_eq!(git_out(&fork, &["log", "-1", "--format=%s", "feature"]).trim(), "Fix");
        archive(&store, &tmp.path().join("w"), &task.id, false).unwrap();
        assert!(!marker.exists(), "the archive command doesn't run in a fork");
        let back = restore(&store, &task.id).unwrap();
        assert!(!Path::new(&back.path).join(".env").exists(), "restoring a fork copies no env files");
    }

    #[test]
    fn archiving_a_pr_worktree_keeps_unsaved_work_unless_forced() {
        let (tmp, repo, _origin) = with_origin();
        std::fs::create_dir_all(repo.join(".diffity")).unwrap();
        std::fs::write(repo.join("team.local.json"), "{}").unwrap();
        let marker = tmp.path().join("archived");
        std::fs::write(
            repo.join(".diffity/workspace.json"),
            format!(r#"{{"copy": ["*.local.json"], "setup": "true", "archive": "touch {}"}}"#, marker.display()),
        )
        .unwrap();
        let root = tmp.path().join("w");
        let store = Store::open_in_memory().unwrap();
        let task = open_pr(&store, &root, &pr_source(&repo, 7)).unwrap();
        let dir = PathBuf::from(&task.path);
        assert!(!dir.join("team.local.json").exists(), "workspace copy globs skip PR worktrees");
        let held = git::list_worktrees(&repo).unwrap().into_iter().find(|tree| tree.branch.as_deref() == Some("feature")).unwrap();
        assert_eq!(find_by_path(&store, &held.path).unwrap().map(|t| t.id), Some(task.id.clone()));

        std::fs::write(dir.join("a.txt"), "edit\n").unwrap();
        let refused = archive(&store, &root, &task.id, false).unwrap_err();
        assert_eq!((refused.code.as_str(), refused.message.as_str()), ("unsaved", "uncommitted edits"));
        commit_round(&store, &task.id).unwrap().unwrap();
        assert_eq!(archive(&store, &root, &task.id, false).unwrap_err().message, "1 unpushed commit");
        std::fs::write(dir.join("b.txt"), "more\n").unwrap();
        commit_round(&store, &task.id).unwrap().unwrap();
        std::fs::write(dir.join("c.txt"), "more\n").unwrap();
        assert_eq!(archive(&store, &root, &task.id, false).unwrap_err().message, "2 unpushed commits and uncommitted edits");
        assert!(dir.exists() && get(&store, &task.id).unwrap().archived_at.is_none());

        let archived = archive(&store, &root, &task.id, true).unwrap();
        assert!(archived.archived_at.is_some() && !dir.exists());
        assert!(!marker.exists(), "the archive command skips PR worktrees");
        assert!(git::list_worktrees(&repo).unwrap().iter().all(|tree| tree.branch.as_deref() != Some("feature")));
        git_in(&repo, &["checkout", "-q", "feature"]);
        assert!(repo.join("c.txt").exists(), "forced work is kept on the branch");
    }

    #[test]
    fn a_clean_pr_worktree_archives_and_frees_its_branch() {
        let (tmp, repo, _origin) = with_origin();
        let root = tmp.path().join("w");
        let store = Store::open_in_memory().unwrap();
        let task = open_pr(&store, &root, &pr_source(&repo, 7)).unwrap();
        archive(&store, &root, &task.id, false).unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        runtime.block_on(crate::github::gitcli::ensure_clean(&task.repo_path, "checking out a PR")).unwrap();
        assert!(git::list_worktrees(&repo).unwrap().iter().all(|tree| tree.branch.as_deref() != Some("feature")));
        git_in(&repo, &["checkout", "-q", "feature"]);
        assert_eq!(git_out(&repo, &["symbolic-ref", "--short", "HEAD"]).trim(), "feature");
    }

    #[test]
    fn reopening_a_pr_worktree_reuses_it_and_fast_forwards() {
        let (tmp, repo, origin) = with_origin();
        let root = tmp.path().join("w");
        let store = Store::open_in_memory().unwrap();
        let task = open_pr(&store, &root, &pr_source(&repo, 7)).unwrap();
        let found = find_pr_task(&store, &task.repo_path, 7).unwrap().unwrap();
        let again = reopen_pr(&store, &found.id).unwrap();
        assert_eq!(again.id, task.id, "an open worktree is reused, not created");
        archive(&store, &root, &task.id, false).unwrap();
        push_from_elsewhere(tmp.path(), &origin, "theirs.txt", "theirs\n");
        let found = find_pr_task(&store, &task.repo_path, 7).unwrap().unwrap();
        let back = reopen_pr(&store, &found.id).unwrap();
        assert_eq!(back.id, task.id);
        assert!(back.archived_at.is_none());
        assert_eq!(git_out(&repo, &["rev-parse", "feature"]), git_out(&origin, &["rev-parse", "feature"]), "a branch strictly behind fast-forwards");
        assert!(Path::new(&back.path).join("theirs.txt").exists());

        let dir = PathBuf::from(&back.path);
        std::fs::write(dir.join("a.txt"), "mine\n").unwrap();
        commit_round(&store, &task.id).unwrap().unwrap();
        let mine = git_out(&dir, &["rev-parse", "HEAD"]);
        push_from_elsewhere(tmp.path(), &origin, "more.txt", "more\n");
        reopen_pr(&store, &task.id).unwrap();
        assert_eq!(git_out(&dir, &["rev-parse", "HEAD"]), mine, "diverged work is never reset");
    }

    #[test]
    fn status_falls_back_to_local_refs_offline() {
        let (tmp, repo, _origin) = with_origin();
        let store = Store::open_in_memory().unwrap();
        let task = open_pr(&store, &tmp.path().join("w"), &pr_source(&repo, 7)).unwrap();
        let dir = PathBuf::from(&task.path);
        std::fs::write(dir.join("a.txt"), "r1\n").unwrap();
        commit_round(&store, &task.id).unwrap().unwrap();
        assert!(!pr_status(&store, &task.id).unwrap().offline);
        git_in(&repo, &["remote", "set-url", "origin", tmp.path().join("gone.git").to_str().unwrap()]);
        let status = pr_status(&store, &task.id).unwrap();
        assert!(status.offline);
        assert_eq!((status.unpushed, status.behind), (1, 0));
        assert!(status.can_push && status.ended.is_none() && !status.merging);
        set_ended(&store, &task.id, "closed").unwrap();
        assert_eq!(pr_status(&store, &task.id).unwrap().ended.as_deref(), Some("closed"));
    }

    #[test]
    fn patch_has_committed_and_uncommitted_changes() {
        let (tmp, repo, _origin) = with_origin();
        let store = Store::open_in_memory().unwrap();
        let task = open_pr(&store, &tmp.path().join("w"), &pr_source(&repo, 7)).unwrap();
        let dir = PathBuf::from(&task.path);
        assert_eq!(pr_patch(&store, &task.id).unwrap(), "");
        std::fs::write(dir.join("a.txt"), "committed\n").unwrap();
        commit_round(&store, &task.id).unwrap().unwrap();
        std::fs::write(dir.join("f.txt"), "edited\n").unwrap();
        std::fs::write(dir.join("new.txt"), "untracked\n").unwrap();
        let patch = pr_patch(&store, &task.id).unwrap();
        assert!(patch.contains("+committed"));
        assert!(patch.contains("+edited"));
        assert!(patch.contains("+untracked") && patch.contains("b/new.txt"));
        let clean = tmp.path().join("clean");
        git_in(tmp.path(), &["clone", "-q", "-b", "feature", tmp.path().join("origin.git").to_str().unwrap(), clean.to_str().unwrap()]);
        git::run_with_stdin(&clean, &["apply", "-"], patch.as_bytes()).unwrap();
        assert_eq!(std::fs::read_to_string(clean.join("new.txt")).unwrap(), "untracked\n");
        assert_eq!(std::fs::read_to_string(clean.join("a.txt")).unwrap(), "committed\n");
    }
}
