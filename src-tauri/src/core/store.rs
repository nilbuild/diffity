use std::path::Path;
use std::sync::{Mutex, MutexGuard};

use rusqlite::{params, Connection, OptionalExtension, Row};

use crate::core::diff::WORKING_TREE_REFS;
use crate::core::error::{AppError, Result};
use crate::core::git;
use crate::core::mentions;
use crate::core::types::{
    AuthorType, ClearedReview, Comment, Guide, GuideContent, NewThread, ProjectData, RecentRepo, Review, ReviewSession, ReviewState, ReviewVerdict, Severity, Side,
    Thread, ThreadSnapshot, ThreadStatus, ViewedFile, TREE_REF,
};

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS repos (
  id TEXT PRIMARY KEY,
  path TEXT NOT NULL UNIQUE,
  name TEXT NOT NULL,
  last_opened_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS review_sessions (
  id TEXT PRIMARY KEY,
  repo_path TEXT NOT NULL,
  ref TEXT NOT NULL,
  created_at TEXT NOT NULL,
  UNIQUE(repo_path, ref)
);

CREATE TABLE IF NOT EXISTS threads (
  id TEXT PRIMARY KEY,
  session_id TEXT NOT NULL REFERENCES review_sessions(id) ON DELETE CASCADE,
  file_path TEXT NOT NULL,
  side TEXT NOT NULL,
  start_line INTEGER NOT NULL,
  end_line INTEGER NOT NULL,
  status TEXT NOT NULL DEFAULT 'open',
  severity TEXT NULL,
  anchor_content TEXT NULL,
  github_thread_id TEXT NULL,
  github_comment_id INTEGER NULL,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_threads_session ON threads(session_id);

CREATE TABLE IF NOT EXISTS comments (
  id TEXT PRIMARY KEY,
  thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
  author_type TEXT NOT NULL,
  author_name TEXT NOT NULL,
  body TEXT NOT NULL,
  github_comment_id INTEGER NULL,
  created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_comments_thread ON comments(thread_id);

CREATE TABLE IF NOT EXISTS viewed_files (
  session_id TEXT NOT NULL,
  file_path TEXT NOT NULL,
  content_hash TEXT NOT NULL,
  PRIMARY KEY(session_id, file_path)
);

CREATE TABLE IF NOT EXISTS chats (
  id TEXT PRIMARY KEY,
  repo_path TEXT NOT NULL,
  agent_id TEXT NOT NULL,
  acp_session_id TEXT NULL,
  mode TEXT NOT NULL,
  title TEXT NOT NULL,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_chats_repo ON chats(repo_path);

CREATE TABLE IF NOT EXISTS chat_messages (
  id TEXT PRIMARY KEY,
  chat_id TEXT NOT NULL REFERENCES chats(id) ON DELETE CASCADE,
  role TEXT NOT NULL,
  content_json TEXT NOT NULL,
  created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_chat_messages_chat ON chat_messages(chat_id);

CREATE TABLE IF NOT EXISTS settings (
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL
);
"#;

const MIGRATION_V2: &str = r#"
CREATE TABLE IF NOT EXISTS reviews (
  id TEXT PRIMARY KEY,
  session_id TEXT NOT NULL REFERENCES review_sessions(id) ON DELETE CASCADE,
  state TEXT NOT NULL DEFAULT 'pending',
  body TEXT NOT NULL DEFAULT '',
  verdict TEXT NULL,
  created_at TEXT NOT NULL,
  submitted_at TEXT NULL
);
CREATE INDEX IF NOT EXISTS idx_reviews_session ON reviews(session_id);
CREATE UNIQUE INDEX IF NOT EXISTS idx_reviews_one_pending ON reviews(session_id) WHERE state = 'pending';
ALTER TABLE threads ADD COLUMN review_id TEXT NULL REFERENCES reviews(id) ON DELETE SET NULL;
ALTER TABLE comments ADD COLUMN pending INTEGER NOT NULL DEFAULT 0;
ALTER TABLE comments ADD COLUMN review_id TEXT NULL REFERENCES reviews(id) ON DELETE SET NULL;
CREATE INDEX IF NOT EXISTS idx_comments_review ON comments(review_id);
"#;

/// `blob_id`: git blob of the file as it was when marked viewed (in the repo's object db), for "changes since viewed".
fn migrate_v3(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS viewed_files (
           session_id TEXT NOT NULL,
           file_path TEXT NOT NULL,
           content_hash TEXT NOT NULL,
           PRIMARY KEY(session_id, file_path)
         );",
    )?;
    let has_blob: bool = conn.query_row(
        "SELECT count(*) > 0 FROM pragma_table_info('viewed_files') WHERE name = 'blob_id'",
        [],
        |r| r.get(0),
    )?;
    if !has_blob {
        conn.execute_batch("ALTER TABLE viewed_files ADD COLUMN blob_id TEXT NULL;")?;
    }
    Ok(())
}

/// Sessions get a `scope`: views relative to HEAD (a checked-out PR's `origin/main...HEAD`, the branch view)
/// are kept per branch, so checking out another PR doesn't show the last one's comments. Existing rows keep an
/// empty scope until a branch opens their view (`get_or_create_session`). Rebuilt to widen the unique key.
fn migrate_v4(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE review_sessions_v4 (
           id TEXT PRIMARY KEY,
           repo_path TEXT NOT NULL,
           ref TEXT NOT NULL,
           scope TEXT NOT NULL DEFAULT '',
           created_at TEXT NOT NULL,
           UNIQUE(repo_path, ref, scope)
         );
         INSERT INTO review_sessions_v4 (id, repo_path, ref, scope, created_at)
           SELECT id, repo_path, ref, '', created_at FROM review_sessions;
         DROP TABLE review_sessions;
         ALTER TABLE review_sessions_v4 RENAME TO review_sessions;",
    )?;
    Ok(())
}

/// Refs whose diff depends on the checked-out branch: anything relative to HEAD, and a bare branch or tag
/// (the branch view: everything since it split off, plus uncommitted changes).
pub fn is_branch_relative(r#ref: &str) -> bool {
    if r#ref.split(|c: char| !c.is_ascii_alphanumeric()).any(|part| part == "HEAD") {
        return true;
    }
    if WORKING_TREE_REFS.contains(&r#ref) || r#ref == TREE_REF || r#ref.contains("..") {
        return false;
    }
    let base = r#ref.split(['~', '^']).next().unwrap_or_default();
    let is_sha = (7..=40).contains(&base.len()) && base.chars().all(|c| c.is_ascii_hexdigit());
    !is_sha && !r#ref.is_empty()
}

/// A bare branch or tag (`main`): the branch view with uncommitted changes. It shares its review with its
/// committed-only twin (`main...HEAD`), see `shared_session_ref`.
pub fn is_all_changes_ref(r#ref: &str) -> bool {
    is_branch_relative(r#ref)
        && !r#ref.contains("..")
        && !r#ref.starts_with("__")
        && !r#ref.split(|c: char| !c.is_ascii_alphanumeric()).any(|part| part == "HEAD")
}

/// The ref a view's review session is stored under: `main` and `main...HEAD` are two views of one review, so
/// comments and Viewed marks follow you when you switch between them.
pub fn shared_session_ref(r#ref: &str) -> String {
    if is_all_changes_ref(r#ref) {
        return format!("{ref}...HEAD", ref = r#ref);
    }
    r#ref.to_string()
}

/// The scope a view of `ref` belongs to in `repo_path`: the checked-out branch (or commit when detached)
/// for branch-relative refs and uncommitted changes, empty otherwise. Uncommitted changes are per branch because
/// checking out another branch (a PR) needs a clean tree, so comments left on them belong to the branch they were on.
pub fn session_scope(repo_path: &str, r#ref: &str) -> String {
    if !is_branch_relative(r#ref) && !WORKING_TREE_REFS.contains(&r#ref) {
        return String::new();
    }
    current_scope(repo_path)
}

/// What a review session holds that is worth coming back to.
pub struct SessionActivity {
    pub session: ReviewSession,
    pub has_guide: bool,
    pub open_threads: u32,
    pub viewed_files: u32,
    pub updated_at: String,
}

/// `main` and `feat` for `main...feat`, a branch read without checking it out. `None` when the head isn't a local
/// branch, or when the base moves with the checkout.
pub fn named_branch<'a>(repo_path: &str, r#ref: &'a str) -> Option<(&'a str, &'a str)> {
    let (base, branch) = r#ref.split_once("...")?;
    if base.is_empty() || is_branch_relative(base) && !is_all_changes_ref(base) {
        return None;
    }
    git::is_local_branch(Path::new(repo_path), branch).ok()?.then_some((base, branch))
}

/// The ref and scope a view's review session is stored under. A branch has one review per base, whether it is
/// checked out (`main`, `main...HEAD`) or read from another branch (`main...feat`).
pub fn session_key(repo_path: &str, r#ref: &str) -> (String, String) {
    match named_branch(repo_path, r#ref) {
        Some((base, branch)) => (format!("{base}...HEAD"), branch.to_string()),
        None => (shared_session_ref(r#ref), session_scope(repo_path, r#ref)),
    }
}

/// A session of uncommitted changes from before those were kept per branch. Nothing records which branch its
/// comments were left on, so no branch claims it (`get_or_create_scoped_session`) and it is never posted to a PR;
/// each comment is kept on a branch by hand (`keep_thread_on_branch`).
pub fn is_legacy_session(r#ref: &str, scope: &str) -> bool {
    scope.is_empty() && WORKING_TREE_REFS.contains(&r#ref)
}

/// The checked-out branch, or `detached@<sha>`; empty outside a git repo.
pub fn current_scope(repo_path: &str) -> String {
    let repo = Path::new(repo_path);
    if let Ok(Some(branch)) = git::current_branch(repo) {
        return branch;
    }
    match git::head_sha(repo) {
        Ok(Some(sha)) => format!("detached@{}", &sha[..sha.len().min(12)]),
        _ => String::new(),
    }
}

/// Threads remember the view they were left in (`view_ref`), since their line numbers belong to it. Branch views
/// (`main`) are folded into their committed-only twin (`main...HEAD`) so both modes share one review.
fn migrate_v5(conn: &Connection) -> Result<()> {
    let has_view_ref: bool = conn.query_row(
        "SELECT count(*) > 0 FROM pragma_table_info('threads') WHERE name = 'view_ref'",
        [],
        |r| r.get(0),
    )?;
    if !has_view_ref {
        conn.execute_batch("ALTER TABLE threads ADD COLUMN view_ref TEXT NULL;")?;
    }
    conn.execute_batch(
        "UPDATE threads SET view_ref = (SELECT ref FROM review_sessions s WHERE s.id = threads.session_id) WHERE view_ref IS NULL;",
    )?;
    let sessions = {
        let mut stmt = conn.prepare("SELECT id, repo_path, ref, scope FROM review_sessions ORDER BY created_at, rowid")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?)))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    for (id, repo_path, r#ref, scope) in sessions {
        if !is_all_changes_ref(&r#ref) {
            continue;
        }
        let shared = shared_session_ref(&r#ref);
        let twin: Option<String> = conn
            .query_row(
                "SELECT id FROM review_sessions WHERE repo_path = ?1 AND ref = ?2 AND scope = ?3",
                params![repo_path, shared, scope],
                |r| r.get(0),
            )
            .optional()?;
        match twin {
            Some(into) => merge_sessions(conn, &id, &into)?,
            None => {
                conn.execute("UPDATE review_sessions SET ref = ?2 WHERE id = ?1", params![id, shared])?;
            }
        }
    }
    Ok(())
}

/// Moves everything of session `from` into `into` and drops `from`. A pending review of `from` is folded into
/// the one of `into` when both have one (one pending review per session).
fn merge_sessions(conn: &Connection, from: &str, into: &str) -> Result<()> {
    if let (Some(old), Some(kept)) = (pending_review_id(conn, from)?, pending_review_id(conn, into)?) {
        conn.execute("UPDATE threads SET review_id = ?2 WHERE review_id = ?1", params![old, kept])?;
        conn.execute("UPDATE comments SET review_id = ?2 WHERE review_id = ?1", params![old, kept])?;
        conn.execute("DELETE FROM reviews WHERE id = ?1", [&old])?;
    }
    conn.execute("UPDATE reviews SET session_id = ?2 WHERE session_id = ?1", params![from, into])?;
    conn.execute("UPDATE threads SET session_id = ?2 WHERE session_id = ?1", params![from, into])?;
    conn.execute(
        "INSERT OR IGNORE INTO viewed_files (session_id, file_path, content_hash, blob_id)
           SELECT ?2, file_path, content_hash, blob_id FROM viewed_files WHERE session_id = ?1",
        params![from, into],
    )?;
    conn.execute("DELETE FROM viewed_files WHERE session_id = ?1", [from])?;
    let has_chats: bool = conn.query_row(
        "SELECT count(*) > 0 FROM sqlite_master WHERE type = 'table' AND name = 'agent_chat_sessions'",
        [],
        |r| r.get(0),
    )?;
    if has_chats {
        conn.execute(
            "UPDATE chats SET repo_path = (SELECT repo_path FROM review_sessions WHERE id = ?2) \
             WHERE id IN (SELECT chat_id FROM agent_chat_sessions WHERE session_id = ?1)",
            params![from, into],
        )?;
        conn.execute("UPDATE agent_chat_sessions SET session_id = ?2 WHERE session_id = ?1", params![from, into])?;
    }
    conn.execute("DELETE FROM review_sessions WHERE id = ?1", [from])?;
    Ok(())
}

/// Guides an agent wrote for a review session, one per session.
const MIGRATION_V6: &str = r#"
CREATE TABLE IF NOT EXISTS guides (
  session_id TEXT PRIMARY KEY REFERENCES review_sessions(id) ON DELETE CASCADE,
  ref TEXT NOT NULL,
  fingerprint TEXT NOT NULL,
  agent_name TEXT NOT NULL,
  content_json TEXT NOT NULL,
  created_at TEXT NOT NULL
);
"#;

/// A draft made from an agent's comment ("Add to my review") links back to it; the agent's comment is resolved once
/// the draft is posted, and the link goes away with the draft.
fn migrate_v7(conn: &Connection) -> Result<()> {
    let has_column: bool = conn.query_row(
        "SELECT count(*) > 0 FROM pragma_table_info('threads') WHERE name = 'promoted_from'",
        [],
        |r| r.get(0),
    )?;
    if !has_column {
        conn.execute_batch("ALTER TABLE threads ADD COLUMN promoted_from TEXT NULL REFERENCES threads(id) ON DELETE SET NULL;")?;
    }
    Ok(())
}

/// Tasks: an agent working in its own worktree and branch, reviewed in rounds (one commit per agent run).
const MIGRATION_V8: &str = r#"
CREATE TABLE IF NOT EXISTS tasks (
  id TEXT PRIMARY KEY,
  repo_path TEXT NOT NULL,
  path TEXT NOT NULL UNIQUE,
  branch TEXT NOT NULL,
  base_ref TEXT NOT NULL,
  base_sha TEXT NOT NULL,
  title TEXT NOT NULL,
  prompt TEXT NOT NULL,
  agent_id TEXT NOT NULL,
  state TEXT NOT NULL,
  owned INTEGER NOT NULL DEFAULT 1,
  pr_number INTEGER NULL,
  pr_url TEXT NULL,
  merged_at TEXT NULL,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  archived_at TEXT NULL
);
CREATE INDEX IF NOT EXISTS idx_tasks_repo ON tasks(repo_path);
CREATE TABLE IF NOT EXISTS task_rounds (
  task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  round INTEGER NOT NULL,
  commit_sha TEXT NOT NULL,
  reviewed_at TEXT NULL,
  created_at TEXT NOT NULL,
  PRIMARY KEY (task_id, round)
);
"#;

/// Where "since last review" starts: the task folder's commit when you last reviewed it.
fn migrate_v9(conn: &Connection) -> Result<()> {
    let has_column: bool = conn
        .prepare("SELECT 1 FROM pragma_table_info('tasks') WHERE name = 'reviewed_head'")?
        .exists([])?;
    if !has_column {
        conn.execute_batch("ALTER TABLE tasks ADD COLUMN reviewed_head TEXT NULL;")?;
    }
    Ok(())
}

/// `addressed_by`: the agent that handled a reviewer's thread; it stays open until the reviewer resolves it.
/// `deleted_github_threads`: GitHub threads deleted in Diffity, so a later sync doesn't pull them back in.
fn migrate_v10(conn: &Connection) -> Result<()> {
    let has_column = conn
        .prepare("SELECT 1 FROM pragma_table_info('threads') WHERE name = 'addressed_by'")?
        .exists([])?;
    if !has_column {
        conn.execute_batch("ALTER TABLE threads ADD COLUMN addressed_by TEXT NULL;")?;
    }
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS deleted_github_threads (
           github_thread_id TEXT PRIMARY KEY,
           deleted_at TEXT NOT NULL
         );",
    )?;
    Ok(())
}

/// `kind`: `conversation` for chats typed in the agent panel, `run` for reviews, fixes and other one-off runs.
fn migrate_v11(conn: &Connection) -> Result<()> {
    let has_table = conn.prepare("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'chats'")?.exists([])?;
    if !has_table {
        return Ok(());
    }
    let has_column = conn
        .prepare("SELECT 1 FROM pragma_table_info('chats') WHERE name = 'kind'")?
        .exists([])?;
    if !has_column {
        conn.execute_batch("ALTER TABLE chats ADD COLUMN kind TEXT NOT NULL DEFAULT 'run';")?;
    }
    Ok(())
}

fn migrate_v12(conn: &Connection) -> Result<()> {
    let has_column = conn
        .prepare("SELECT 1 FROM pragma_table_info('tasks') WHERE name = 'kind'")?
        .exists([])?;
    if !has_column {
        conn.execute_batch(
            "ALTER TABLE tasks ADD COLUMN kind TEXT NOT NULL DEFAULT 'task';
             ALTER TABLE tasks ADD COLUMN head_remote TEXT NULL;
             ALTER TABLE tasks ADD COLUMN head_url TEXT NULL;
             ALTER TABLE tasks ADD COLUMN head_repo TEXT NULL;
             ALTER TABLE tasks ADD COLUMN head_ref TEXT NULL;
             ALTER TABLE tasks ADD COLUMN cross_repo INTEGER NOT NULL DEFAULT 0;
             ALTER TABLE tasks ADD COLUMN maintainer_can_modify INTEGER NOT NULL DEFAULT 0;",
        )?;
    }
    Ok(())
}

fn migrate_v13(conn: &Connection) -> Result<()> {
    let has_column = conn
        .prepare("SELECT 1 FROM pragma_table_info('tasks') WHERE name = 'ended'")?
        .exists([])?;
    if !has_column {
        conn.execute_batch("ALTER TABLE tasks ADD COLUMN ended TEXT NULL;")?;
    }
    Ok(())
}

/// Terminal agents reviewing a PR in its review copy used to file their comments under a session of the copy's
/// folder, which no view shows. Moves them to the session of the repo the copy was made from.
fn migrate_v14(conn: &Connection) -> Result<()> {
    let sessions = {
        let mut stmt = conn.prepare("SELECT id, repo_path, ref, scope FROM review_sessions")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?)))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    let repos: std::collections::BTreeSet<&str> = sessions.iter().map(|(_, repo, _, _)| repo.as_str()).collect();
    for (id, copy, r#ref, scope) in &sessions {
        let Some(repo) = crate::core::review_copy::source_among(copy, repos.iter().copied()) else {
            continue;
        };
        let twin: Option<String> = conn
            .query_row(
                "SELECT id FROM review_sessions WHERE repo_path = ?1 AND ref = ?2 AND scope = ?3",
                params![repo, r#ref, scope],
                |r| r.get(0),
            )
            .optional()?;
        match twin {
            Some(into) => {
                conn.execute("UPDATE OR IGNORE guides SET session_id = ?2 WHERE session_id = ?1", params![id, into])?;
                conn.execute("DELETE FROM guides WHERE session_id = ?1", [id])?;
                merge_sessions(conn, id, &into)?;
            }
            None => {
                conn.execute("UPDATE review_sessions SET repo_path = ?2 WHERE id = ?1", params![id, repo])?;
            }
        }
    }
    Ok(())
}

const SCHEMA_VERSION: i64 = 14;

pub struct Store {
    conn: Mutex<Connection>,
}

impl Store {
    pub fn open(path: impl AsRef<Path>) -> Result<Store> {
        let path = path.as_ref();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        Self::init(conn)
    }

    pub fn open_in_memory() -> Result<Store> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Store> {
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "busy_timeout", 5000)?;
        // Off while migrating: rebuilding a table (v4) must not cascade-delete the rows that reference it.
        conn.pragma_update(None, "foreign_keys", "OFF")?;
        Self::migrate(&conn)?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        Ok(Store {
            conn: Mutex::new(conn),
        })
    }

    fn migrate(conn: &Connection) -> Result<()> {
        let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if version >= SCHEMA_VERSION {
            return Ok(());
        }
        conn.execute_batch("BEGIN")?;
        let applied = (|| -> Result<()> {
            if version < 1 {
                conn.execute_batch(SCHEMA)?;
            }
            if version < 2 {
                conn.execute_batch(MIGRATION_V2)?;
            }
            if version < 3 {
                migrate_v3(conn)?;
            }
            if version < 4 {
                migrate_v4(conn)?;
            }
            if version < 5 {
                migrate_v5(conn)?;
            }
            if version < 6 {
                conn.execute_batch(MIGRATION_V6)?;
            }
            if version < 7 {
                migrate_v7(conn)?;
            }
            if version < 8 {
                conn.execute_batch(MIGRATION_V8)?;
            }
            if version < 9 {
                migrate_v9(conn)?;
            }
            if version < 10 {
                migrate_v10(conn)?;
            }
            if version < 11 {
                migrate_v11(conn)?;
            }
            if version < 12 {
                migrate_v12(conn)?;
            }
            if version < 13 {
                migrate_v13(conn)?;
            }
            if version < 14 {
                migrate_v14(conn)?;
            }
            conn.pragma_update(None, "user_version", SCHEMA_VERSION)?;
            Ok(())
        })();
        if let Err(e) = applied {
            let _ = conn.execute_batch("ROLLBACK");
            return Err(e);
        }
        conn.execute_batch("COMMIT")?;
        Ok(())
    }

    /// Locks the underlying connection. Keep the guard short-lived; never hold it across `.await`.
    pub fn conn(&self) -> Result<MutexGuard<'_, Connection>> {
        self.conn
            .lock()
            .map_err(|_| AppError::internal("store mutex poisoned"))
    }
}


pub fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

pub fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

pub fn side_str(s: Side) -> &'static str {
    match s {
        Side::Old => "old",
        Side::New => "new",
    }
}

fn parse_side(s: &str) -> Side {
    if s == "old" {
        return Side::Old;
    }
    Side::New
}

pub fn status_str(s: ThreadStatus) -> &'static str {
    match s {
        ThreadStatus::Open => "open",
        ThreadStatus::Resolved => "resolved",
        ThreadStatus::Dismissed => "dismissed",
    }
}

fn parse_status(s: &str) -> ThreadStatus {
    match s {
        "resolved" => ThreadStatus::Resolved,
        "dismissed" => ThreadStatus::Dismissed,
        _ => ThreadStatus::Open,
    }
}

pub fn severity_str(s: Severity) -> &'static str {
    match s {
        Severity::MustFix => "must-fix",
        Severity::Suggestion => "suggestion",
        Severity::Nit => "nit",
        Severity::Question => "question",
    }
}

fn parse_severity(s: &str) -> Option<Severity> {
    match s {
        "must-fix" => Some(Severity::MustFix),
        "suggestion" => Some(Severity::Suggestion),
        "nit" => Some(Severity::Nit),
        "question" => Some(Severity::Question),
        _ => None,
    }
}

pub fn author_str(a: AuthorType) -> &'static str {
    match a {
        AuthorType::User => "user",
        AuthorType::Agent => "agent",
        AuthorType::Github => "github",
    }
}

fn parse_author(s: &str) -> AuthorType {
    match s {
        "agent" => AuthorType::Agent,
        "github" => AuthorType::Github,
        _ => AuthorType::User,
    }
}

fn default_author_name(a: AuthorType) -> &'static str {
    match a {
        AuthorType::User => "You",
        AuthorType::Agent => "Agent",
        AuthorType::Github => "GitHub",
    }
}

/// Result of an idempotent GitHub import.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpsertOutcome {
    Inserted,
    Updated,
    Unchanged,
}

const THREAD_COLS: &str = "id, session_id, file_path, side, start_line, end_line, status, severity, anchor_content, github_thread_id, created_at, updated_at, review_id, view_ref, promoted_from, addressed_by";
const COMMENT_COLS: &str = "id, thread_id, author_type, author_name, body, github_comment_id, created_at, pending, review_id";
const REVIEW_COLS: &str = "id, session_id, state, body, verdict, created_at, submitted_at";

fn row_to_thread(r: &Row) -> rusqlite::Result<Thread> {
    let side: String = r.get(3)?;
    let status: String = r.get(6)?;
    let severity: Option<String> = r.get(7)?;
    Ok(Thread {
        id: r.get(0)?,
        session_id: r.get(1)?,
        file_path: r.get(2)?,
        side: parse_side(&side),
        start_line: r.get(4)?,
        end_line: r.get(5)?,
        status: parse_status(&status),
        severity: severity.as_deref().and_then(parse_severity),
        anchor_content: r.get(8)?,
        github_thread_id: r.get(9)?,
        comments: Vec::new(),
        created_at: r.get(10)?,
        updated_at: r.get(11)?,
        pending: false,
        review_id: r.get(12)?,
        view_ref: r.get(13)?,
        promoted_from: r.get(14)?,
        addressed_by: r.get(15)?,
    })
}

fn row_to_comment(r: &Row) -> rusqlite::Result<Comment> {
    let author: String = r.get(2)?;
    let author_type = parse_author(&author);
    let body: String = r.get(4)?;
    let mentions_agent = author_type == AuthorType::User && mentions::mentions_agent(&body);
    Ok(Comment {
        id: r.get(0)?,
        thread_id: r.get(1)?,
        author_type,
        author_name: r.get(3)?,
        body,
        github_comment_id: r.get(5)?,
        created_at: r.get(6)?,
        pending: r.get::<_, i64>(7)? != 0,
        review_id: r.get(8)?,
        mentions_agent,
    })
}

fn with_comments(conn: &Connection, thread: Thread) -> Result<Thread> {
    let comments = load_comments(conn, &thread.id)?;
    let pending = comments.first().is_some_and(|c| c.pending);
    Ok(Thread {
        comments,
        pending,
        ..thread
    })
}

fn load_comments(conn: &Connection, thread_id: &str) -> Result<Vec<Comment>> {
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT {COMMENT_COLS} FROM comments WHERE thread_id = ?1 ORDER BY created_at, rowid"
    ))?;
    let rows = stmt.query_map([thread_id], row_to_comment)?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

fn load_thread(conn: &Connection, thread_id: &str) -> Result<Thread> {
    let thread = conn
        .query_row(
            &format!("SELECT {THREAD_COLS} FROM threads WHERE id = ?1"),
            [thread_id],
            row_to_thread,
        )
        .optional()?
        .ok_or_else(|| AppError::not_found(format!("thread {thread_id} not found")))?;
    with_comments(conn, thread)
}

struct CommentRow<'a> {
    author_type: AuthorType,
    author_name: &'a str,
    body: &'a str,
    github_comment_id: Option<i64>,
    created_at: &'a str,
    review_id: Option<&'a str>,
}

impl<'a> CommentRow<'a> {
    fn new(author_type: AuthorType, author_name: &'a str, body: &'a str, created_at: &'a str) -> Self {
        CommentRow {
            author_type,
            author_name,
            body,
            github_comment_id: None,
            created_at,
            review_id: None,
        }
    }
}

/// Inserts a comment; it is a pending draft when `review_id` is set.
fn insert_comment(conn: &Connection, thread_id: &str, c: CommentRow<'_>) -> Result<()> {
    conn.execute(
        "INSERT INTO comments (id, thread_id, author_type, author_name, body, github_comment_id, created_at, pending, review_id)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            new_id(),
            thread_id,
            author_str(c.author_type),
            c.author_name,
            c.body,
            c.github_comment_id,
            c.created_at,
            c.review_id.is_some() as i64,
            c.review_id
        ],
    )?;
    Ok(())
}

fn thread_is_pending(conn: &Connection, thread_id: &str) -> Result<bool> {
    let pending: Option<i64> = conn
        .query_row(
            "SELECT pending FROM comments WHERE thread_id = ?1 ORDER BY created_at, rowid LIMIT 1",
            [thread_id],
            |r| r.get(0),
        )
        .optional()?;
    Ok(pending.unwrap_or(0) != 0)
}

fn parse_review_state(s: &str) -> ReviewState {
    if s == "submitted" {
        return ReviewState::Submitted;
    }
    ReviewState::Pending
}

pub fn verdict_str(v: ReviewVerdict) -> &'static str {
    match v {
        ReviewVerdict::Comment => "comment",
        ReviewVerdict::Approve => "approve",
        ReviewVerdict::RequestChanges => "requestChanges",
    }
}

fn parse_verdict(s: &str) -> Option<ReviewVerdict> {
    match s {
        "comment" => Some(ReviewVerdict::Comment),
        "approve" => Some(ReviewVerdict::Approve),
        "requestChanges" => Some(ReviewVerdict::RequestChanges),
        _ => None,
    }
}

fn row_to_review(r: &Row) -> rusqlite::Result<Review> {
    let state: String = r.get(2)?;
    let verdict: Option<String> = r.get(4)?;
    let body: String = r.get(3)?;
    Ok(Review {
        id: r.get(0)?,
        session_id: r.get(1)?,
        state: parse_review_state(&state),
        body_mentions_agent: mentions::mentions_agent(&body),
        body,
        verdict: verdict.as_deref().and_then(parse_verdict),
        pending_count: 0,
        comment_count: 0,
        thread_ids: Vec::new(),
        mentioned_thread_ids: Vec::new(),
        created_at: r.get(5)?,
        submitted_at: r.get(6)?,
    })
}

fn fill_review(conn: &Connection, review: Review) -> Result<Review> {
    let mut stmt = conn.prepare_cached(
        "SELECT thread_id, pending, author_type, body FROM comments WHERE review_id = ?1 ORDER BY created_at, rowid",
    )?;
    let rows = stmt
        .query_map([&review.id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)? != 0,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut out = review;
    for (thread_id, pending, author, body) in rows {
        out.comment_count += 1;
        if pending {
            out.pending_count += 1;
        }
        if !out.thread_ids.contains(&thread_id) {
            out.thread_ids.push(thread_id.clone());
        }
        let mentions = parse_author(&author) == AuthorType::User && mentions::mentions_agent(&body);
        if mentions && !out.mentioned_thread_ids.contains(&thread_id) {
            out.mentioned_thread_ids.push(thread_id);
        }
    }
    Ok(out)
}

fn load_review(conn: &Connection, review_id: &str) -> Result<Review> {
    let review = conn
        .query_row(
            &format!("SELECT {REVIEW_COLS} FROM reviews WHERE id = ?1"),
            [review_id],
            row_to_review,
        )
        .optional()?
        .ok_or_else(|| AppError::not_found(format!("review {review_id} not found")))?;
    fill_review(conn, review)
}

fn pending_review_id(conn: &Connection, session_id: &str) -> Result<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT id FROM reviews WHERE session_id = ?1 AND state = 'pending'",
            [session_id],
            |r| r.get(0),
        )
        .optional()?)
}

fn ensure_pending_review(conn: &Connection, session_id: &str) -> Result<String> {
    if let Some(id) = pending_review_id(conn, session_id)? {
        return Ok(id);
    }
    let id = new_id();
    conn.execute(
        "INSERT INTO reviews (id, session_id, state, body, created_at) VALUES (?1, ?2, 'pending', '', ?3)",
        params![id, session_id, now()],
    )?;
    Ok(id)
}

fn touch_thread(conn: &Connection, thread_id: &str, ts: &str) -> Result<()> {
    conn.execute("UPDATE threads SET updated_at = ?1 WHERE id = ?2", params![ts, thread_id])?;
    Ok(())
}

/// Records the GitHub ids of the threads matching `filter` (`?1` bound to `value`) as deleted in Diffity.
fn load_guide(conn: &Connection, session_id: &str) -> Result<Option<Guide>> {
    let row = conn
        .query_row(
            "SELECT ref, fingerprint, agent_name, content_json, created_at FROM guides WHERE session_id = ?1",
            [session_id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                ))
            },
        )
        .optional()?;
    let Some((r#ref, fingerprint, agent_name, content, created_at)) = row else {
        return Ok(None);
    };
    let content: GuideContent =
        serde_json::from_str(&content).map_err(|e| AppError::internal(format!("decode guide: {e}")))?;
    Ok(Some(Guide {
        session_id: session_id.to_string(),
        r#ref,
        fingerprint,
        agent_name,
        created_at,
        content,
    }))
}

fn remember_deleted_github(conn: &Connection, filter: &str, value: &str) -> Result<()> {
    conn.execute(
        &format!(
            "INSERT OR IGNORE INTO deleted_github_threads (github_thread_id, deleted_at)
             SELECT github_thread_id, ?2 FROM threads WHERE {filter} AND github_thread_id IS NOT NULL"
        ),
        params![value, now()],
    )?;
    Ok(())
}

fn thread_session(conn: &Connection, thread_id: &str) -> Result<String> {
    conn.query_row("SELECT session_id FROM threads WHERE id = ?1", [thread_id], |r| r.get(0))
        .optional()?
        .ok_or_else(|| AppError::not_found(format!("thread {thread_id} not found")))
}

impl Store {
    // ---- repos ----

    /// Records a repo open (insert or bump `last_opened_at`).
    pub fn touch_repo(&self, path: &str, name: &str) -> Result<()> {
        self.conn()?.execute(
            "INSERT INTO repos (id, path, name, last_opened_at)
             SELECT ?1, ?2, ?3, ?4 WHERE NOT EXISTS (SELECT 1 FROM tasks WHERE path = ?2)
             ON CONFLICT(path) DO UPDATE SET name = excluded.name, last_opened_at = excluded.last_opened_at",
            params![new_id(), path, name, now()],
        )?;
        Ok(())
    }

    pub fn recent_repos(&self, limit: u32) -> Result<Vec<RecentRepo>> {
        let conn = self.conn()?;
        let mut stmt = conn.prepare(
            "SELECT path, name, last_opened_at FROM repos WHERE path NOT IN (SELECT path FROM tasks)
             ORDER BY last_opened_at DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map([limit], |r| {
            Ok(RecentRepo {
                path: r.get(0)?,
                name: r.get(1)?,
                last_opened_at: r.get(2)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn remove_repo(&self, path: &str) -> Result<()> {
        self.conn()?.execute("DELETE FROM repos WHERE path = ?1", [path])?;
        Ok(())
    }

    // ---- sessions ----

    /// Get-or-create the review session of a view, keyed by (repo_path, shared ref, scope); see `session_key`.
    /// The returned session carries the view's own `ref`.
    pub fn get_or_create_session(&self, repo_path: &str, r#ref: &str) -> Result<ReviewSession> {
        let (shared, scope) = session_key(repo_path, r#ref);
        self.adopt_named_session(repo_path, &shared, &scope)?;
        self.retire_sessions_before_branch(repo_path, &scope)?;
        let session = self.get_or_create_scoped_session(repo_path, &shared, &scope)?;
        Ok(ReviewSession {
            r#ref: r#ref.to_string(),
            ..session
        })
    }

    /// Reviews of `main...feat` used to be separate from the review of `feat` while checked out. The first time
    /// either is opened, the separate one joins the branch's.
    fn adopt_named_session(&self, repo_path: &str, shared: &str, scope: &str) -> Result<()> {
        let Some(base) = shared.strip_suffix("...HEAD").filter(|_| !scope.is_empty()) else {
            return Ok(());
        };
        let mut conn = self.conn()?;
        let id_of = |conn: &Connection, r#ref: &str, scope: &str| {
            conn.query_row(
                "SELECT id FROM review_sessions WHERE repo_path = ?1 AND ref = ?2 AND scope = ?3",
                params![repo_path, r#ref, scope],
                |r| r.get::<_, String>(0),
            )
            .optional()
        };
        let Some(from) = id_of(&conn, &format!("{base}...{scope}"), "")? else {
            return Ok(());
        };
        let Some(into) = id_of(&conn, shared, scope)? else {
            conn.execute("UPDATE review_sessions SET ref = ?2, scope = ?3 WHERE id = ?1", params![from, shared, scope])?;
            return Ok(());
        };
        let tx = conn.transaction()?;
        tx.execute("UPDATE OR IGNORE guides SET session_id = ?2 WHERE session_id = ?1", params![from, into])?;
        tx.execute("DELETE FROM guides WHERE session_id = ?1", [&from])?;
        merge_sessions(&tx, &from, &into)?;
        tx.commit()?;
        Ok(())
    }

    /// A branch deleted and created again under the same name holds new work, so sessions from before it was
    /// created move to a dated scope: their guide, comments and viewed marks stop showing on the new branch but stay
    /// listed with the repo's threads.
    fn retire_sessions_before_branch(&self, repo_path: &str, branch: &str) -> Result<()> {
        if branch.is_empty() || branch.starts_with("detached@") {
            return Ok(());
        }
        let Some(created) = git::branch_created_at(Path::new(repo_path), branch)?.and_then(|secs| chrono::DateTime::from_timestamp(secs, 0)) else {
            return Ok(());
        };
        let cutoff = created.to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let conn = self.conn()?;
        let stale = conn
            .prepare_cached("SELECT id FROM review_sessions WHERE repo_path = ?1 AND scope = ?2 AND created_at < ?3")?
            .query_map(params![repo_path, branch, cutoff], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let label = format!("{branch} (before {})", created.format("%Y-%m-%d"));
        for id in stale {
            let moved = conn.execute("UPDATE OR IGNORE review_sessions SET scope = ?2 WHERE id = ?1", params![id, label])?;
            if moved == 0 {
                conn.execute("UPDATE review_sessions SET scope = ?2 WHERE id = ?1", params![id, format!("{label} {}", &id[..8.min(id.len())])])?;
            }
        }
        Ok(())
    }

    pub fn get_or_create_scoped_session(&self, repo_path: &str, r#ref: &str, scope: &str) -> Result<ReviewSession> {
        let conn = self.conn()?;
        if !scope.is_empty() && !WORKING_TREE_REFS.contains(&r#ref) {
            conn.execute(
                "UPDATE review_sessions SET scope = ?3 WHERE repo_path = ?1 AND ref = ?2 AND scope = '' \
                 AND NOT EXISTS (SELECT 1 FROM review_sessions WHERE repo_path = ?1 AND ref = ?2 AND scope = ?3)",
                params![repo_path, r#ref, scope],
            )?;
        }
        conn.execute(
            "INSERT OR IGNORE INTO review_sessions (id, repo_path, ref, scope, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![new_id(), repo_path, r#ref, scope, now()],
        )?;
        let id: String = conn.query_row(
            "SELECT id FROM review_sessions WHERE repo_path = ?1 AND ref = ?2 AND scope = ?3",
            params![repo_path, r#ref, scope],
            |r| r.get(0),
        )?;
        Ok(ReviewSession {
            id,
            repo_path: repo_path.to_string(),
            r#ref: r#ref.to_string(),
            scope: scope.to_string(),
        })
    }

    pub fn move_viewed_review(&self, repo_path: &str, number: u64, view_setting: &str) -> Result<bool> {
        self.move_viewed_review_to(repo_path, repo_path, number, view_setting)
    }

    pub fn move_viewed_review_to(&self, from_repo: &str, to_repo: &str, number: u64, view_setting: &str) -> Result<bool> {
        let from: Vec<(String, String)> = self
            .conn()?
            .prepare_cached("SELECT id, ref FROM review_sessions WHERE repo_path = ?1")?
            .query_map([from_repo], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?
            .into_iter()
            .filter(|(_, r#ref)| crate::core::review_copy::viewed_pr_number(r#ref) == Some(number))
            .collect();
        let moved = !from.is_empty();
        for (id, from_ref) in from {
            let base = from_ref.split_once("...").map_or(from_ref.as_str(), |(base, _)| base);
            let into = self.get_or_create_session(to_repo, &format!("{base}...HEAD"))?;
            let mut conn = self.conn()?;
            let tx = conn.transaction()?;
            tx.execute(
                "UPDATE comments SET thread_id = (SELECT k.id FROM threads k JOIN threads d ON d.github_thread_id = k.github_thread_id \
                   WHERE d.id = comments.thread_id AND k.session_id = ?2) \
                 WHERE github_comment_id IS NULL AND thread_id IN (SELECT d.id FROM threads d JOIN threads k \
                   ON k.github_thread_id = d.github_thread_id WHERE d.session_id = ?1 AND k.session_id = ?2)",
                params![id, into.id],
            )?;
            tx.execute(
                "DELETE FROM threads WHERE session_id = ?1 AND github_thread_id IN \
                 (SELECT github_thread_id FROM threads WHERE session_id = ?2 AND github_thread_id IS NOT NULL)",
                params![id, into.id],
            )?;
            tx.execute(
                "UPDATE threads SET view_ref = ?2 WHERE session_id = ?1 AND (view_ref IS NULL OR view_ref = ?3)",
                params![id, into.r#ref, from_ref],
            )?;
            tx.execute(
                "UPDATE OR IGNORE guides SET session_id = ?2, ref = ?3 WHERE session_id = ?1",
                params![id, into.id, into.r#ref],
            )?;
            tx.execute("DELETE FROM guides WHERE session_id = ?1", [&id])?;
            merge_sessions(&tx, &id, &into.id)?;
            tx.commit()?;
        }
        self.conn()?.execute("DELETE FROM settings WHERE key = ?1", [view_setting])?;
        Ok(moved)
    }

    pub fn get_session_by_id(&self, session_id: &str) -> Result<ReviewSession> {
        self.conn()?
            .query_row(
                "SELECT id, repo_path, ref, scope FROM review_sessions WHERE id = ?1",
                [session_id],
                |r| {
                    Ok(ReviewSession {
                        id: r.get(0)?,
                        repo_path: r.get(1)?,
                        r#ref: r.get(2)?,
                        scope: r.get(3)?,
                    })
                },
            )
            .optional()?
            .ok_or_else(|| AppError::not_found(format!("session {session_id} not found")))
    }

    // ---- threads ----

    /// Threads of a session (oldest first) with their comments, optionally filtered by status.
    pub fn list_threads(&self, session_id: &str, status: Option<ThreadStatus>) -> Result<Vec<Thread>> {
        let conn = self.conn()?;
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT {THREAD_COLS} FROM threads WHERE session_id = ?1 AND (?2 IS NULL OR status = ?2) ORDER BY created_at, rowid"
        ))?;
        let threads = stmt
            .query_map(params![session_id, status.map(status_str)], row_to_thread)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        threads
            .into_iter()
            .map(|t| with_comments(&conn, t))
            .collect()
    }

    /// Every thread in every review session of a repo, with its session, most recently updated first.
    pub fn list_repo_threads(&self, repo_path: &str) -> Result<Vec<(ReviewSession, Thread)>> {
        let conn = self.conn()?;
        let cols = THREAD_COLS
            .split(", ")
            .map(|c| format!("t.{c}"))
            .collect::<Vec<_>>()
            .join(", ");
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT {cols}, s.ref, s.scope FROM threads t JOIN review_sessions s ON s.id = t.session_id \
             WHERE s.repo_path = ?1 ORDER BY t.updated_at DESC, t.rowid DESC"
        ))?;
        let rows = stmt
            .query_map([repo_path], |r| Ok((row_to_thread(r)?, r.get::<_, String>(16)?, r.get::<_, String>(17)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        rows.into_iter()
            .map(|(thread, r#ref, scope)| {
                let session = ReviewSession {
                    id: thread.session_id.clone(),
                    repo_path: repo_path.to_string(),
                    r#ref,
                    scope,
                };
                Ok((session, with_comments(&conn, thread)?))
            })
            .collect()
    }

    /// The sessions of a repo with a guide or open threads, most recently touched first.
    pub fn sessions_with_activity(&self, repo_path: &str) -> Result<Vec<SessionActivity>> {
        let conn = self.conn()?;
        let mut stmt = conn.prepare_cached(
            "SELECT s.id, s.ref, s.scope, g.session_id IS NOT NULL, count(t.id),
                    max(coalesce(max(t.updated_at), ''), coalesce(g.created_at, '')) AS touched,
                    (SELECT count(*) FROM viewed_files v WHERE v.session_id = s.id)
               FROM review_sessions s
               LEFT JOIN guides g ON g.session_id = s.id
               LEFT JOIN threads t ON t.session_id = s.id AND t.status = 'open'
              WHERE s.repo_path = ?1
              GROUP BY s.id
             HAVING g.session_id IS NOT NULL OR count(t.id) > 0
              ORDER BY touched DESC",
        )?;
        let rows = stmt.query_map([repo_path], |r| {
            Ok(SessionActivity {
                session: ReviewSession {
                    id: r.get(0)?,
                    repo_path: repo_path.to_string(),
                    r#ref: r.get(1)?,
                    scope: r.get(2)?,
                },
                has_guide: r.get(3)?,
                open_threads: r.get(4)?,
                updated_at: r.get(5)?,
                viewed_files: r.get(6)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn get_thread(&self, thread_id: &str) -> Result<Thread> {
        load_thread(&*self.conn()?, thread_id)
    }

    /// Finds a thread by full id or unique prefix (>= 8 chars), optionally scoped to a session.
    pub fn find_thread_by_prefix(&self, prefix: &str, session_id: Option<&str>) -> Result<Thread> {
        let prefix = prefix.trim();
        let conn = self.conn()?;
        let exact: Option<String> = conn
            .query_row(
                "SELECT id FROM threads WHERE id = ?1 AND (?2 IS NULL OR session_id = ?2)",
                params![prefix, session_id],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(id) = exact {
            return load_thread(&conn, &id);
        }
        if prefix.len() < 8 {
            return Err(AppError::not_found(format!(
                "thread '{prefix}' not found (use at least 8 characters of the id)"
            )));
        }
        let escaped = prefix.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_");
        let mut stmt = conn.prepare(
            "SELECT id FROM threads WHERE id LIKE ?1 ESCAPE '\\' AND (?2 IS NULL OR session_id = ?2) LIMIT 2",
        )?;
        let ids = stmt
            .query_map(params![format!("{escaped}%"), session_id], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        match ids.as_slice() {
            [id] => load_thread(&conn, id),
            [] => Err(AppError::not_found(format!("thread '{prefix}' not found"))),
            _ => Err(AppError::invalid(format!("thread id prefix '{prefix}' is ambiguous"))),
        }
    }

    pub fn create_thread(&self, input: &NewThread) -> Result<Thread> {
        if input.body.trim().is_empty() {
            return Err(AppError::invalid("comment body is empty"));
        }
        let mut conn = self.conn()?;
        let tx = conn.transaction()?;
        let exists: bool = tx
            .query_row("SELECT 1 FROM review_sessions WHERE id = ?1", [&input.session_id], |_| Ok(true))
            .optional()?
            .unwrap_or(false);
        if !exists {
            return Err(AppError::not_found(format!("session {} not found", input.session_id)));
        }
        let id = new_id();
        let ts = now();
        let (start, end) = if input.end_line < input.start_line {
            (input.end_line, input.start_line)
        } else {
            (input.start_line, input.end_line)
        };
        let author_type = input.author_type.unwrap_or(AuthorType::User);
        let pending = input.pending.unwrap_or(false);
        if pending && author_type != AuthorType::User {
            return Err(AppError::invalid("only user comments can be pending"));
        }
        if let Some(source) = &input.promoted_from {
            let taken: bool = tx
                .query_row("SELECT 1 FROM threads WHERE promoted_from = ?1", [source], |_| Ok(true))
                .optional()?
                .unwrap_or(false);
            if taken {
                return Err(AppError::invalid("this comment is already in your review"));
            }
        }
        let review_id = if pending {
            Some(ensure_pending_review(&tx, &input.session_id)?)
        } else {
            None
        };
        tx.execute(
            "INSERT INTO threads (id, session_id, file_path, side, start_line, end_line, status, severity, anchor_content, created_at, updated_at, review_id, view_ref, promoted_from)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'open', ?7, ?8, ?9, ?9, ?10, COALESCE(?11, (SELECT ref FROM review_sessions WHERE id = ?2)), ?12)",
            params![
                id,
                input.session_id,
                input.file_path,
                side_str(input.side),
                start,
                end,
                input.severity.map(severity_str),
                input.anchor_content,
                ts,
                review_id,
                input.view_ref,
                input.promoted_from
            ],
        )?;
        let author_name = input
            .author_name
            .clone()
            .filter(|n| !n.trim().is_empty())
            .unwrap_or_else(|| default_author_name(author_type).to_string());
        insert_comment(
            &tx,
            &id,
            CommentRow {
                review_id: review_id.as_deref(),
                ..CommentRow::new(author_type, &author_name, &input.body, &ts)
            },
        )?;
        let thread = load_thread(&tx, &id)?;
        tx.commit()?;
        Ok(thread)
    }

    /// Appends a published comment. A user reply to a resolved/dismissed thread reopens it.
    pub fn add_reply(
        &self,
        thread_id: &str,
        body: &str,
        author_type: AuthorType,
        author_name: Option<&str>,
    ) -> Result<Thread> {
        self.add_reply_with(thread_id, body, author_type, author_name, false)
    }

    /// Appends a comment. `pending` adds a user draft to the session's pending review (created on demand);
    /// replies to a pending thread are always pending. Published user replies reopen resolved/dismissed threads.
    pub fn add_reply_with(
        &self,
        thread_id: &str,
        body: &str,
        author_type: AuthorType,
        author_name: Option<&str>,
        pending: bool,
    ) -> Result<Thread> {
        if body.trim().is_empty() {
            return Err(AppError::invalid("comment body is empty"));
        }
        let mut conn = self.conn()?;
        let tx = conn.transaction()?;
        let session_id = thread_session(&tx, thread_id)?;
        let pending = author_type == AuthorType::User && (pending || thread_is_pending(&tx, thread_id)?);
        let review_id = if pending {
            Some(ensure_pending_review(&tx, &session_id)?)
        } else {
            None
        };
        let ts = now();
        let name = author_name
            .filter(|n| !n.trim().is_empty())
            .unwrap_or(default_author_name(author_type));
        insert_comment(
            &tx,
            thread_id,
            CommentRow {
                review_id: review_id.as_deref(),
                ..CommentRow::new(author_type, name, body, &ts)
            },
        )?;
        if pending {
            touch_thread(&tx, thread_id, &ts)?;
        } else if author_type == AuthorType::User {
            tx.execute(
                "UPDATE threads SET status = 'open', addressed_by = NULL, updated_at = ?1 WHERE id = ?2",
                params![ts, thread_id],
            )?;
        } else {
            touch_thread(&tx, thread_id, &ts)?;
        }
        let thread = load_thread(&tx, thread_id)?;
        tx.commit()?;
        Ok(thread)
    }

    /// Edits a comment body. Returns the owning session id.
    pub fn edit_comment(&self, comment_id: &str, body: &str) -> Result<String> {
        if body.trim().is_empty() {
            return Err(AppError::invalid("comment body is empty"));
        }
        let conn = self.conn()?;
        let thread_id = self.comment_thread(&conn, comment_id)?;
        conn.execute("UPDATE comments SET body = ?1 WHERE id = ?2", params![body, comment_id])?;
        touch_thread(&conn, &thread_id, &now())?;
        thread_session(&conn, &thread_id)
    }

    /// Deletes a comment; deleting the last comment deletes the thread. Returns the owning session id.
    pub fn delete_comment(&self, comment_id: &str) -> Result<String> {
        let mut conn = self.conn()?;
        let tx = conn.transaction()?;
        let thread_id = self.comment_thread(&tx, comment_id)?;
        let session_id = thread_session(&tx, &thread_id)?;
        tx.execute("DELETE FROM comments WHERE id = ?1", [comment_id])?;
        let remaining: i64 =
            tx.query_row("SELECT count(*) FROM comments WHERE thread_id = ?1", [&thread_id], |r| r.get(0))?;
        if remaining == 0 {
            tx.execute("DELETE FROM threads WHERE id = ?1", [&thread_id])?;
        } else {
            touch_thread(&tx, &thread_id, &now())?;
        }
        tx.commit()?;
        Ok(session_id)
    }

    /// Resolves the agent comments that posted drafts were made from (`promoted_from`). Returns their sessions.
    pub fn resolve_promoted_sources(&self, posted_thread_ids: &[String]) -> Result<Vec<String>> {
        let conn = self.conn()?;
        let mut sessions = Vec::new();
        for id in posted_thread_ids {
            let source: Option<(String, String)> = conn
                .query_row(
                    "SELECT s.id, s.session_id FROM threads t JOIN threads s ON s.id = t.promoted_from \
                     WHERE t.id = ?1 AND s.status = 'open'",
                    [id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let Some((source_id, session_id)) = source else {
                continue;
            };
            conn.execute(
                "UPDATE threads SET status = 'resolved', updated_at = ?2 WHERE id = ?1",
                params![source_id, now()],
            )?;
            sessions.push(session_id);
        }
        Ok(sessions)
    }

    /// Moves a thread of a legacy session (`is_legacy_session`) into the checked-out branch's session of its view.
    /// A draft of a GitHub review stays a local comment. Returns the sessions it left and joined.
    pub fn keep_thread_on_branch(&self, thread_id: &str) -> Result<(String, String)> {
        let (from, view_ref) = {
            let conn = self.conn()?;
            conn.query_row("SELECT session_id, view_ref FROM threads WHERE id = ?1", [thread_id], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
            })
            .optional()?
            .ok_or_else(|| AppError::not_found(format!("thread {thread_id} not found")))?
        };
        let session = self.get_session_by_id(&from)?;
        if !is_legacy_session(&session.r#ref, &session.scope) {
            return Err(AppError::invalid("this comment already belongs to a branch"));
        }
        let into = self.get_or_create_session(&session.repo_path, view_ref.as_deref().unwrap_or(&session.r#ref))?.id;
        let mut conn = self.conn()?;
        let tx = conn.transaction()?;
        tx.execute(
            "UPDATE threads SET session_id = ?2, review_id = NULL, updated_at = ?3 WHERE id = ?1",
            params![thread_id, into, now()],
        )?;
        tx.execute("UPDATE comments SET review_id = NULL, pending = 0 WHERE thread_id = ?1", [thread_id])?;
        tx.commit()?;
        Ok((from, into))
    }

    /// Deletes a thread and its comments, returning it as it was. A GitHub thread is remembered so sync doesn't
    /// pull it back in.
    pub fn delete_thread(&self, thread_id: &str) -> Result<ThreadSnapshot> {
        let mut conn = self.conn()?;
        let tx = conn.transaction()?;
        let thread = load_thread(&tx, thread_id)?;
        let github_comment_id: Option<i64> =
            tx.query_row("SELECT github_comment_id FROM threads WHERE id = ?1", [thread_id], |r| r.get(0))?;
        remember_deleted_github(&tx, "id = ?1", thread_id)?;
        tx.execute("DELETE FROM threads WHERE id = ?1", [thread_id])?;
        tx.commit()?;
        Ok(ThreadSnapshot { thread, github_comment_id })
    }

    /// Puts a deleted thread back with its ids, comments and GitHub links (Undo).
    pub fn restore_thread(&self, snapshot: &ThreadSnapshot) -> Result<Thread> {
        let t = &snapshot.thread;
        let mut conn = self.conn()?;
        let tx = conn.transaction()?;
        let exists = |table: &str, id: Option<&str>| -> Result<bool> {
            let Some(id) = id else {
                return Ok(false);
            };
            Ok(tx.prepare(&format!("SELECT 1 FROM {table} WHERE id = ?1"))?.exists([id])?)
        };
        if !exists("review_sessions", Some(&t.session_id))? {
            return Err(AppError::not_found("the comment's view no longer exists"));
        }
        let review_id = t.review_id.as_deref().filter(|id| exists("reviews", Some(id)).unwrap_or(false));
        let promoted_from = t.promoted_from.as_deref().filter(|id| exists("threads", Some(id)).unwrap_or(false));
        tx.execute(
            "INSERT INTO threads (id, session_id, file_path, side, start_line, end_line, status, severity, anchor_content,
               github_thread_id, github_comment_id, created_at, updated_at, review_id, view_ref, promoted_from, addressed_by)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
            params![
                t.id,
                t.session_id,
                t.file_path,
                side_str(t.side),
                t.start_line,
                t.end_line,
                status_str(t.status),
                t.severity.map(severity_str),
                t.anchor_content,
                t.github_thread_id,
                snapshot.github_comment_id,
                t.created_at,
                t.updated_at,
                review_id,
                t.view_ref,
                promoted_from,
                t.addressed_by,
            ],
        )?;
        for c in &t.comments {
            let comment_review = c.review_id.as_deref().filter(|id| exists("reviews", Some(id)).unwrap_or(false));
            tx.execute(
                "INSERT INTO comments (id, thread_id, author_type, author_name, body, github_comment_id, created_at, pending, review_id)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    c.id,
                    t.id,
                    author_str(c.author_type),
                    c.author_name,
                    c.body,
                    c.github_comment_id,
                    c.created_at,
                    (c.pending && comment_review.is_some()) as i64,
                    comment_review,
                ],
            )?;
        }
        if let Some(github_thread_id) = &t.github_thread_id {
            tx.execute("DELETE FROM deleted_github_threads WHERE github_thread_id = ?1", [github_thread_id])?;
        }
        let thread = load_thread(&tx, &t.id)?;
        tx.commit()?;
        Ok(thread)
    }

    pub fn delete_all_threads(&self, session_id: &str) -> Result<usize> {
        let mut conn = self.conn()?;
        let tx = conn.transaction()?;
        remember_deleted_github(&tx, "session_id = ?1", session_id)?;
        let n = tx.execute("DELETE FROM threads WHERE session_id = ?1", [session_id])?;
        tx.commit()?;
        Ok(n)
    }

    pub fn clear_review(&self, session_id: &str) -> Result<ClearedReview> {
        let mut conn = self.conn()?;
        let tx = conn.transaction()?;
        let ids: Vec<(String, Option<i64>)> = tx
            .prepare("SELECT id, github_comment_id FROM threads WHERE session_id = ?1 ORDER BY created_at, rowid")?
            .query_map([session_id], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let threads = ids
            .iter()
            .map(|(id, github_comment_id)| Ok(ThreadSnapshot { thread: load_thread(&tx, id)?, github_comment_id: *github_comment_id }))
            .collect::<Result<Vec<_>>>()?;
        let viewed: Vec<ViewedFile> = tx
            .prepare("SELECT file_path, content_hash, blob_id FROM viewed_files WHERE session_id = ?1 ORDER BY file_path")?
            .query_map([session_id], |r| Ok(ViewedFile { file_path: r.get(0)?, content_hash: r.get(1)?, blob_id: r.get(2)? }))?
            .collect::<rusqlite::Result<_>>()?;
        let guide = load_guide(&tx, session_id)?;
        remember_deleted_github(&tx, "session_id = ?1", session_id)?;
        tx.execute("DELETE FROM threads WHERE session_id = ?1", [session_id])?;
        tx.execute("DELETE FROM viewed_files WHERE session_id = ?1", [session_id])?;
        tx.execute("DELETE FROM guides WHERE session_id = ?1", [session_id])?;
        tx.commit()?;
        Ok(ClearedReview { session_id: session_id.to_string(), threads, viewed, guide })
    }

    pub fn restore_review(&self, cleared: &ClearedReview) -> Result<()> {
        let mut first_error = None;
        for snapshot in &cleared.threads {
            let exists = self.conn()?.prepare("SELECT 1 FROM threads WHERE id = ?1")?.exists([&snapshot.thread.id])?;
            if exists {
                continue;
            }
            if let Err(error) = self.restore_thread(snapshot) {
                first_error.get_or_insert(error);
            }
        }
        {
            let mut conn = self.conn()?;
            let tx = conn.transaction()?;
            for file in &cleared.viewed {
                tx.execute(
                    "INSERT OR IGNORE INTO viewed_files (session_id, file_path, content_hash, blob_id) VALUES (?1, ?2, ?3, ?4)",
                    params![cleared.session_id, file.file_path, file.content_hash, file.blob_id],
                )?;
            }
            tx.commit()?;
        }
        if let Some(guide) = &cleared.guide {
            if self.get_guide(&cleared.session_id)?.is_none() {
                self.save_guide(guide)?;
            }
        }
        match first_error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    /// Marks a reviewer's thread as handled by an agent: it stays open (the reviewer resolves it) and gets the
    /// agent's summary as a reply.
    pub fn mark_addressed(&self, thread_id: &str, summary: Option<&str>, agent_name: &str) -> Result<Thread> {
        let mut conn = self.conn()?;
        let tx = conn.transaction()?;
        thread_session(&tx, thread_id)?;
        let ts = now();
        tx.execute(
            "UPDATE threads SET status = 'open', addressed_by = ?1, updated_at = ?2 WHERE id = ?3",
            params![agent_name, ts, thread_id],
        )?;
        let body = summary.map(str::trim).filter(|s| !s.is_empty()).unwrap_or("Done.");
        insert_comment(&tx, thread_id, CommentRow::new(AuthorType::Agent, agent_name, body, &ts))?;
        let thread = load_thread(&tx, thread_id)?;
        tx.commit()?;
        Ok(thread)
    }

    /// Sets status; a non-empty `summary` is appended as a comment by `Agent`.
    pub fn set_thread_status(&self, thread_id: &str, status: ThreadStatus, summary: Option<&str>) -> Result<Thread> {
        self.set_thread_status_as(thread_id, status, summary, AuthorType::Agent, None)
    }

    /// Like `set_thread_status` but with an explicit author for the summary comment.
    pub fn set_thread_status_as(
        &self,
        thread_id: &str,
        status: ThreadStatus,
        summary: Option<&str>,
        author_type: AuthorType,
        author_name: Option<&str>,
    ) -> Result<Thread> {
        let mut conn = self.conn()?;
        let tx = conn.transaction()?;
        thread_session(&tx, thread_id)?;
        let ts = now();
        tx.execute(
            "UPDATE threads SET status = ?1, addressed_by = NULL, updated_at = ?2 WHERE id = ?3",
            params![status_str(status), ts, thread_id],
        )?;
        if let Some(summary) = summary.filter(|s| !s.trim().is_empty()) {
            let name = author_name
                .filter(|n| !n.trim().is_empty())
                .unwrap_or(default_author_name(author_type));
            insert_comment(&tx, thread_id, CommentRow::new(author_type, name, summary, &ts))?;
        }
        let thread = load_thread(&tx, thread_id)?;
        tx.commit()?;
        Ok(thread)
    }

    fn comment_thread(&self, conn: &Connection, comment_id: &str) -> Result<String> {
        conn.query_row("SELECT thread_id FROM comments WHERE id = ?1", [comment_id], |r| r.get(0))
            .optional()?
            .ok_or_else(|| AppError::not_found(format!("comment {comment_id} not found")))
    }

    pub fn get_comment(&self, comment_id: &str) -> Result<Comment> {
        self.conn()?
            .query_row(
                &format!("SELECT {COMMENT_COLS} FROM comments WHERE id = ?1"),
                [comment_id],
                row_to_comment,
            )
            .optional()?
            .ok_or_else(|| AppError::not_found(format!("comment {comment_id} not found")))
    }

    // ---- reviews ----

    pub fn get_pending_review(&self, session_id: &str) -> Result<Option<Review>> {
        let conn = self.conn()?;
        pending_review_id(&conn, session_id)?
            .map(|id| load_review(&conn, &id))
            .transpose()
    }

    /// Get-or-create the session's pending review (at most one per session).
    pub fn start_review(&self, session_id: &str) -> Result<Review> {
        let mut conn = self.conn()?;
        let tx = conn.transaction()?;
        let exists: bool = tx
            .query_row("SELECT 1 FROM review_sessions WHERE id = ?1", [session_id], |_| Ok(true))
            .optional()?
            .unwrap_or(false);
        if !exists {
            return Err(AppError::not_found(format!("session {session_id} not found")));
        }
        let id = ensure_pending_review(&tx, session_id)?;
        let review = load_review(&tx, &id)?;
        tx.commit()?;
        Ok(review)
    }

    pub fn get_review(&self, review_id: &str) -> Result<Review> {
        load_review(&*self.conn()?, review_id)
    }

    /// Reviews of a session, oldest first (the pending one included).
    pub fn list_reviews(&self, session_id: &str) -> Result<Vec<Review>> {
        let conn = self.conn()?;
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT {REVIEW_COLS} FROM reviews WHERE session_id = ?1 ORDER BY created_at, rowid"
        ))?;
        let reviews = stmt
            .query_map([session_id], row_to_review)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        reviews.into_iter().map(|r| fill_review(&conn, r)).collect()
    }

    /// Publishes every pending comment of the session's review and stamps it submitted.
    /// Published comments are re-stamped with the submit time; replies reopen resolved/dismissed threads.
    /// Without a pending review, a non-empty body or a non-comment verdict submits a body-only review.
    /// A `None` verdict is a local review (no pull request): it only publishes the comments.
    pub fn submit_review(
        &self,
        session_id: &str,
        body: &str,
        verdict: impl Into<Option<ReviewVerdict>>,
    ) -> Result<Review> {
        let verdict: Option<ReviewVerdict> = verdict.into();
        let body = body.trim();
        let mut conn = self.conn()?;
        let tx = conn.transaction()?;
        let pending_id = pending_review_id(&tx, session_id)?;
        let pending_count: i64 = match &pending_id {
            Some(id) => tx.query_row(
                "SELECT count(*) FROM comments WHERE review_id = ?1 AND pending = 1",
                [id],
                |r| r.get(0),
            )?,
            None => 0,
        };
        if pending_count == 0 && body.is_empty() && matches!(verdict, None | Some(ReviewVerdict::Comment)) {
            return Err(AppError::invalid("the review has no comments and no summary"));
        }
        let review_id = match pending_id {
            Some(id) => id,
            None => {
                let exists: bool = tx
                    .query_row("SELECT 1 FROM review_sessions WHERE id = ?1", [session_id], |_| Ok(true))
                    .optional()?
                    .unwrap_or(false);
                if !exists {
                    return Err(AppError::not_found(format!("session {session_id} not found")));
                }
                ensure_pending_review(&tx, session_id)?
            }
        };
        let ts = now();
        tx.execute(
            "UPDATE threads SET status = 'open', updated_at = ?2
             WHERE id IN (SELECT thread_id FROM comments WHERE review_id = ?1 AND pending = 1)",
            params![review_id, ts],
        )?;
        tx.execute(
            "UPDATE comments SET pending = 0, created_at = ?2 WHERE review_id = ?1 AND pending = 1",
            params![review_id, ts],
        )?;
        tx.execute(
            "UPDATE reviews SET state = 'submitted', body = ?2, verdict = ?3, submitted_at = ?4 WHERE id = ?1",
            params![review_id, body, verdict.map(verdict_str), ts],
        )?;
        let review = load_review(&tx, &review_id)?;
        tx.commit()?;
        Ok(review)
    }

    /// Deletes the session's pending review with its draft threads and replies. Returns whether one existed.
    pub fn discard_review(&self, session_id: &str) -> Result<bool> {
        let mut conn = self.conn()?;
        let tx = conn.transaction()?;
        let Some(review_id) = pending_review_id(&tx, session_id)? else {
            return Ok(false);
        };
        tx.execute("DELETE FROM threads WHERE review_id = ?1", [&review_id])?;
        tx.execute("DELETE FROM comments WHERE review_id = ?1 AND pending = 1", [&review_id])?;
        tx.execute("DELETE FROM reviews WHERE id = ?1", [&review_id])?;
        tx.commit()?;
        Ok(true)
    }

    // ---- github sync ----

    /// Sets the GitHub review-thread node id and/or the root review comment's database id.
    /// `None` leaves the existing value untouched.
    pub fn update_thread_github_ids(
        &self,
        thread_id: &str,
        github_thread_id: Option<&str>,
        github_comment_id: Option<i64>,
    ) -> Result<()> {
        let n = self.conn()?.execute(
            "UPDATE threads SET github_thread_id = COALESCE(?1, github_thread_id), github_comment_id = COALESCE(?2, github_comment_id) WHERE id = ?3",
            params![github_thread_id, github_comment_id, thread_id],
        )?;
        if n == 0 {
            return Err(AppError::not_found(format!("thread {thread_id} not found")));
        }
        Ok(())
    }

    /// Root GitHub review comment id of a synced thread.
    pub fn thread_github_comment_id(&self, thread_id: &str) -> Result<Option<i64>> {
        self.conn()?
            .query_row("SELECT github_comment_id FROM threads WHERE id = ?1", [thread_id], |r| r.get(0))
            .optional()?
            .ok_or_else(|| AppError::not_found(format!("thread {thread_id} not found")))
    }

    pub fn set_comment_github_id(&self, comment_id: &str, github_comment_id: i64) -> Result<()> {
        let n = self.conn()?.execute(
            "UPDATE comments SET github_comment_id = ?1 WHERE id = ?2",
            params![github_comment_id, comment_id],
        )?;
        if n == 0 {
            return Err(AppError::not_found(format!("comment {comment_id} not found")));
        }
        Ok(())
    }

    pub fn find_thread_by_github_id(&self, session_id: &str, github_thread_id: &str) -> Result<Option<Thread>> {
        let conn = self.conn()?;
        let id: Option<String> = conn
            .query_row(
                "SELECT id FROM threads WHERE session_id = ?1 AND github_thread_id = ?2",
                params![session_id, github_thread_id],
                |r| r.get(0),
            )
            .optional()?;
        id.map(|id| load_thread(&conn, &id)).transpose()
    }

    pub fn find_comment_by_github_id(&self, github_comment_id: i64) -> Result<Option<Comment>> {
        Ok(self
            .conn()?
            .query_row(
                &format!("SELECT {COMMENT_COLS} FROM comments WHERE github_comment_id = ?1"),
                [github_comment_id],
                row_to_comment,
            )
            .optional()?)
    }

    /// Imports a GitHub comment into `thread_id` idempotently, keyed by `github_comment_id`.
    /// Existing comments get their body updated when it changed.
    pub fn add_github_comment(
        &self,
        thread_id: &str,
        github_comment_id: i64,
        author_name: &str,
        body: &str,
        created_at: Option<&str>,
    ) -> Result<UpsertOutcome> {
        let mut conn = self.conn()?;
        let tx = conn.transaction()?;
        thread_session(&tx, thread_id)?;
        let existing: Option<(String, String)> = tx
            .query_row(
                "SELECT id, body FROM comments WHERE github_comment_id = ?1",
                [github_comment_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let outcome = match existing {
            Some((_, old_body)) if old_body == body => UpsertOutcome::Unchanged,
            Some((id, _)) => {
                tx.execute("UPDATE comments SET body = ?1 WHERE id = ?2", params![body, id])?;
                touch_thread(&tx, thread_id, &now())?;
                UpsertOutcome::Updated
            }
            None => {
                let ts = created_at.map(str::to_string).unwrap_or_else(now);
                insert_comment(
                    &tx,
                    thread_id,
                    CommentRow {
                        github_comment_id: Some(github_comment_id),
                        ..CommentRow::new(AuthorType::Github, author_name, body, &ts)
                    },
                )?;
                touch_thread(&tx, thread_id, &now())?;
                UpsertOutcome::Inserted
            }
        };
        tx.commit()?;
        Ok(outcome)
    }

    // ---- guides ----

    /// Replaces the session's guide.
    pub fn save_guide(&self, guide: &Guide) -> Result<()> {
        let content = serde_json::to_string(&guide.content)
            .map_err(|e| AppError::internal(format!("encode guide: {e}")))?;
        self.conn()?.execute(
            "INSERT INTO guides (session_id, ref, fingerprint, agent_name, content_json, created_at)
               VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(session_id) DO UPDATE SET ref = excluded.ref, fingerprint = excluded.fingerprint,
               agent_name = excluded.agent_name, content_json = excluded.content_json, created_at = excluded.created_at",
            params![guide.session_id, guide.r#ref, guide.fingerprint, guide.agent_name, content, guide.created_at],
        )?;
        Ok(())
    }

    pub fn get_guide(&self, session_id: &str) -> Result<Option<Guide>> {
        let conn = self.conn()?;
        load_guide(&conn, session_id)
    }

    pub fn delete_guide(&self, session_id: &str) -> Result<()> {
        self.conn()?.execute("DELETE FROM guides WHERE session_id = ?1", [session_id])?;
        Ok(())
    }

    // ---- viewed files ----

    pub fn list_viewed(&self, session_id: &str) -> Result<Vec<ViewedFile>> {
        let conn = self.conn()?;
        let mut stmt = conn.prepare(
            "SELECT file_path, content_hash, blob_id FROM viewed_files WHERE session_id = ?1 ORDER BY file_path",
        )?;
        let rows = stmt.query_map([session_id], |r| {
            Ok(ViewedFile {
                file_path: r.get(0)?,
                content_hash: r.get(1)?,
                blob_id: r.get(2)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn get_viewed(&self, session_id: &str, file_path: &str) -> Result<Option<ViewedFile>> {
        Ok(self
            .conn()?
            .query_row(
                "SELECT file_path, content_hash, blob_id FROM viewed_files WHERE session_id = ?1 AND file_path = ?2",
                params![session_id, file_path],
                |r| {
                    Ok(ViewedFile {
                        file_path: r.get(0)?,
                        content_hash: r.get(1)?,
                        blob_id: r.get(2)?,
                    })
                },
            )
            .optional()?)
    }

    /// Marks a file viewed (`blob_id`: its content snapshot, when one was stored) or clears the mark.
    pub fn set_viewed(
        &self,
        session_id: &str,
        file_path: &str,
        content_hash: &str,
        blob_id: Option<&str>,
        viewed: bool,
    ) -> Result<()> {
        let conn = self.conn()?;
        if !viewed {
            conn.execute(
                "DELETE FROM viewed_files WHERE session_id = ?1 AND file_path = ?2",
                params![session_id, file_path],
            )?;
            return Ok(());
        }
        conn.execute(
            "INSERT INTO viewed_files (session_id, file_path, content_hash, blob_id) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(session_id, file_path) DO UPDATE SET content_hash = excluded.content_hash, blob_id = excluded.blob_id",
            params![session_id, file_path, content_hash, blob_id],
        )?;
        Ok(())
    }

    // ---- settings ----

    pub fn get_setting(&self, key: &str) -> Result<Option<String>> {
        Ok(self
            .conn()?
            .query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| r.get(0))
            .optional()?)
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        self.conn()?.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    // ---- data (Settings → Data) ----

    /// Every project with local data: comments (threads), Claude chats and submitted or pending reviews.
    pub fn project_data(&self) -> Result<Vec<ProjectData>> {
        let conn = self.conn()?;
        let mut stmt = conn.prepare(
            "WITH paths AS (
               SELECT repo_path AS path FROM review_sessions
               UNION SELECT repo_path FROM chats
               UNION SELECT path FROM repos
             )
             SELECT p.path,
                    (SELECT name FROM repos WHERE path = p.path),
                    (SELECT count(*) FROM threads t JOIN review_sessions s ON s.id = t.session_id WHERE s.repo_path = p.path),
                    (SELECT count(*) FROM chats WHERE repo_path = p.path),
                    (SELECT count(*) FROM reviews r JOIN review_sessions s ON s.id = r.session_id WHERE s.repo_path = p.path)
             FROM paths p ORDER BY p.path",
        )?;
        let rows = stmt.query_map([], |r| {
            let repo_path: String = r.get(0)?;
            let name: Option<String> = r.get(1)?;
            Ok(ProjectData {
                name: name.unwrap_or_else(|| {
                    Path::new(&repo_path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| repo_path.clone())
                }),
                repo_path,
                comments: r.get(2)?,
                chats: r.get(3)?,
                reviews: r.get(4)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Deletes a project's comments, replies, reviews, viewed marks, Claude chats and PR return point. Its git repo, settings and
    /// anything on GitHub are untouched.
    pub fn clear_project_data(&self, repo_path: &str) -> Result<()> {
        let mut conn = self.conn()?;
        let tx = conn.transaction()?;
        tx.execute(
            "DELETE FROM viewed_files WHERE session_id IN (SELECT id FROM review_sessions WHERE repo_path = ?1)",
            [repo_path],
        )?;
        tx.execute("DELETE FROM review_sessions WHERE repo_path = ?1", [repo_path])?;
        tx.execute("DELETE FROM chats WHERE repo_path = ?1", [repo_path])?;
        tx.execute("DELETE FROM settings WHERE key = ?1", [format!("pr.return:{repo_path}")])?;
        tx.commit()?;
        Ok(())
    }

    /// Deletes every project's data (PR return points included) plus the recent projects list. Settings (theme, editor, Claude and GitHub
    /// preferences) and logins are kept; `cache_keys` are settings that only cache data and go too.
    pub fn reset_all_data(&self, cache_keys: &[&str]) -> Result<()> {
        let mut conn = self.conn()?;
        let tx = conn.transaction()?;
        tx.execute_batch(
            "DELETE FROM viewed_files;
             DELETE FROM review_sessions;
             DELETE FROM chats;
             DELETE FROM repos;
             DELETE FROM settings WHERE key LIKE 'pr.return:%';",
        )?;
        for key in cache_keys {
            tx.execute("DELETE FROM settings WHERE key = ?1", [key])?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn delete_setting(&self, key: &str) -> Result<()> {
        self.conn()?.execute("DELETE FROM settings WHERE key = ?1", [key])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrates_in_memory() {
        let store = Store::open_in_memory().unwrap();
        let n: i64 = store
            .conn()
            .unwrap()
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE type='table'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 13);
    }

    #[test]
    fn clearing_and_resetting_drop_pr_return_points() {
        let store = Store::open_in_memory().unwrap();
        store.set_setting("pr.return:/a", "{}").unwrap();
        store.set_setting("pr.return:/b", "{}").unwrap();
        store.set_setting("theme", "dark").unwrap();
        store.clear_project_data("/a").unwrap();
        assert_eq!(store.get_setting("pr.return:/a").unwrap(), None);
        assert!(store.get_setting("pr.return:/b").unwrap().is_some());
        store.reset_all_data(&[]).unwrap();
        assert_eq!(store.get_setting("pr.return:/b").unwrap(), None);
        assert_eq!(store.get_setting("theme").unwrap().as_deref(), Some("dark"));
    }

    #[test]
    fn saves_replaces_and_deletes_a_guide() {
        use crate::core::types::{GuideAttention, GuideChapter};
        let store = Store::open_in_memory().unwrap();
        let session = store.get_or_create_session("/repo", "work").unwrap();
        assert!(store.get_guide(&session.id).unwrap().is_none());
        let mut guide = Guide {
            session_id: session.id.clone(),
            r#ref: "work".into(),
            fingerprint: "f1".into(),
            agent_name: "Claude Code".into(),
            created_at: now(),
            content: GuideContent {
                summary: "Adds a cache".into(),
                before: None,
                after: Some("Reads hit memory first".into()),
                diagram: None,
                flow: Vec::new(),
                chapters: vec![GuideChapter {
                    title: "Cache".into(),
                    summary: "Keeps files in memory".into(),
                    points: vec!["Keyed by path".into()],
                    focus: vec!["Eviction order".into()],
                    attention: GuideAttention::High,
                    phase: None,
                    files: vec!["src/cache.ts".into()],
                    notes: Vec::new(),
                    impact: Vec::new(),
                }],
            },
        };
        store.save_guide(&guide).unwrap();
        assert_eq!(store.get_guide(&session.id).unwrap().unwrap().content, guide.content);
        guide.fingerprint = "f2".into();
        guide.content.chapters.clear();
        store.save_guide(&guide).unwrap();
        let saved = store.get_guide(&session.id).unwrap().unwrap();
        assert_eq!(saved.fingerprint, "f2");
        assert!(saved.content.chapters.is_empty());
        store.delete_guide(&session.id).unwrap();
        assert!(store.get_guide(&session.id).unwrap().is_none());
    }

    #[test]
    fn checking_out_a_viewed_pr_keeps_one_review() {
        let store = Store::open_in_memory().unwrap();
        let viewed = store.get_or_create_session("/r", "origin/main...refs/diffity/pr/12").unwrap();
        let other = store.get_or_create_session("/r", "origin/main...refs/diffity/pr/13").unwrap();
        store
            .conn()
            .unwrap()
            .execute_batch(&format!(
                "INSERT INTO threads (id, session_id, file_path, side, start_line, end_line, status, created_at, updated_at, view_ref)
                   VALUES ('t1', '{v}', 'a.rs', 'new', 1, 1, 'open', 'x', 'x', 'origin/main...refs/diffity/pr/12'),
                          ('t2', '{o}', 'b.rs', 'new', 1, 1, 'open', 'x', 'x', 'origin/main...refs/diffity/pr/13'),
                          ('dup', '{v}', 'c.rs', 'new', 1, 1, 'open', 'x', 'x', 'origin/main...refs/diffity/pr/12');
                 UPDATE threads SET github_thread_id = 'G' WHERE id = 'dup';
                 INSERT INTO comments (id, thread_id, author_type, author_name, body, github_comment_id, created_at)
                   VALUES ('c1', 'dup', 'user', 'me', 'synced', 7, 'x'), ('c2', 'dup', 'user', 'me', 'draft reply', NULL, 'z');
                 INSERT INTO viewed_files (session_id, file_path, content_hash) VALUES ('{v}', 'a.rs', 'h');
                 INSERT INTO guides (session_id, ref, fingerprint, agent_name, content_json, created_at)
                   VALUES ('{v}', 'origin/main...refs/diffity/pr/12', 'f', 'Claude', '{{}}', 'x');",
                v = viewed.id,
                o = other.id
            ))
            .unwrap();

        let branch = store.get_or_create_session("/r", "origin/main...HEAD").unwrap();
        store
            .conn()
            .unwrap()
            .execute_batch(&format!(
                "INSERT INTO threads (id, session_id, file_path, side, start_line, end_line, status, created_at, updated_at, github_thread_id)
                   VALUES ('kept', '{b}', 'c.rs', 'new', 1, 1, 'open', 'x', 'x', 'G');
                 INSERT INTO comments (id, thread_id, author_type, author_name, body, github_comment_id, created_at)
                   VALUES ('c0', 'kept', 'user', 'me', 'synced', 7, 'a');",
                b = branch.id
            ))
            .unwrap();

        store.set_setting("pr.view:/r#12", "{}").unwrap();
        assert!(store.move_viewed_review("/r", 12, "pr.view:/r#12").unwrap());
        assert!(store.get_setting("pr.view:/r#12").unwrap().is_none());

        let threads = store.list_threads(&branch.id, None).unwrap();
        assert_eq!(threads.len(), 2);
        let moved = threads.iter().find(|t| t.id == "t1").unwrap();
        assert_eq!(moved.view_ref.as_deref(), Some("origin/main...HEAD"));
        let kept = threads.iter().find(|t| t.id == "kept").unwrap();
        let bodies: Vec<_> = kept.comments.iter().map(|c| c.body.as_str()).collect();
        assert_eq!(bodies, vec!["synced", "draft reply"]);
        assert!(store.get_session_by_id(&viewed.id).is_err());
        assert_eq!(store.list_threads(&other.id, None).unwrap().len(), 1);
        let marks: i64 = store
            .conn()
            .unwrap()
            .query_row("SELECT count(*) FROM viewed_files WHERE session_id = ?1", [&branch.id], |r| r.get(0))
            .unwrap();
        assert_eq!(marks, 1);
        let guide: String = store
            .conn()
            .unwrap()
            .query_row("SELECT ref FROM guides WHERE session_id = ?1", [&branch.id], |r| r.get(0))
            .unwrap();
        assert_eq!(guide, "origin/main...HEAD");
        assert!(!store.move_viewed_review("/r", 12, "pr.view:/r#12").unwrap());
    }

    #[test]
    fn a_viewed_review_moves_into_a_pr_worktree() {
        let store = Store::open_in_memory().unwrap();
        let viewed = store.get_or_create_session("/r", "origin/main...refs/diffity/pr/12").unwrap();
        let worktree = store.get_or_create_session("/w", "origin/main...HEAD").unwrap();
        store
            .conn()
            .unwrap()
            .execute_batch(&format!(
                "INSERT INTO threads (id, session_id, file_path, side, start_line, end_line, status, created_at, updated_at, view_ref, github_thread_id)
                   VALUES ('t1', '{v}', 'a.rs', 'new', 1, 1, 'open', 'x', 'x', 'origin/main...refs/diffity/pr/12', NULL),
                          ('dup', '{v}', 'c.rs', 'new', 1, 1, 'open', 'x', 'x', 'origin/main...refs/diffity/pr/12', 'G'),
                          ('kept', '{w}', 'c.rs', 'new', 1, 1, 'open', 'x', 'x', 'origin/main...HEAD', 'G');
                 INSERT INTO viewed_files (session_id, file_path, content_hash) VALUES ('{v}', 'a.rs', 'h');",
                v = viewed.id,
                w = worktree.id
            ))
            .unwrap();
        store.set_setting("pr.view:/r#12", "{}").unwrap();
        assert!(store.move_viewed_review_to("/r", "/w", 12, "pr.view:/r#12").unwrap());
        assert!(store.get_setting("pr.view:/r#12").unwrap().is_none());
        assert!(store.get_session_by_id(&viewed.id).is_err());
        let threads = store.list_threads(&worktree.id, None).unwrap();
        let mut ids: Vec<_> = threads.iter().map(|t| t.id.as_str()).collect();
        ids.sort();
        assert_eq!(ids, vec!["kept", "t1"]);
        assert_eq!(threads.iter().find(|t| t.id == "t1").unwrap().view_ref.as_deref(), Some("origin/main...HEAD"));
        assert!(store.list_repo_threads("/r").unwrap().is_empty());
        assert_eq!(store.list_viewed(&worktree.id).unwrap().len(), 1);
    }

    #[test]
    fn v4_keeps_sessions_and_their_threads() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(SCHEMA).unwrap();
        conn.execute_batch(MIGRATION_V2).unwrap();
        migrate_v3(&conn).unwrap();
        conn.pragma_update(None, "user_version", 3).unwrap();
        conn.execute_batch(
            "INSERT INTO review_sessions (id, repo_path, ref, created_at) VALUES ('s1', '/r', 'origin/main...HEAD', 'x');
             INSERT INTO threads (id, session_id, file_path, side, start_line, end_line, status, created_at, updated_at)
               VALUES ('t1', 's1', 'a.rs', 'new', 1, 1, 'open', 'x', 'x');",
        )
        .unwrap();

        let store = Store::init(conn).unwrap();
        let session = store.get_session_by_id("s1").unwrap();
        assert_eq!(session.scope, "");
        assert_eq!(store.list_threads("s1", None).unwrap().len(), 1);
        let fk: bool = store.conn().unwrap().pragma_query_value(None, "foreign_keys", |r| r.get(0)).unwrap();
        assert!(fk);
    }

    #[test]
    fn v14_moves_review_copy_sessions_to_their_repo() {
        let store = Store::open_in_memory().unwrap();
        let copies = Path::new("/data/review-copies");
        let copy = crate::core::review_copy::path_for(copies, Path::new("/r"), 220);
        let copy = copy.to_str().unwrap();
        let other = crate::core::review_copy::path_for(copies, Path::new("/r"), 221);
        let other = other.to_str().unwrap();
        let pr = "origin/main...refs/diffity/pr/220";
        {
            let conn = store.conn().unwrap();
            conn.execute(
                "INSERT INTO review_sessions (id, repo_path, ref, scope, created_at) VALUES
                   ('real', '/r', ?1, '', 'x'), ('copy', ?2, ?1, '', 'x'), ('lone', ?3, 'origin/main...refs/diffity/pr/221', '', 'x')",
                params![pr, copy, other],
            )
            .unwrap();
            conn.execute_batch(
                "INSERT INTO threads (id, session_id, file_path, side, start_line, end_line, status, created_at, updated_at) VALUES
                   ('t1', 'copy', 'a.rs', 'new', 1, 1, 'open', 'x', 'x'), ('t2', 'lone', 'a.rs', 'new', 1, 1, 'open', 'x', 'x');",
            )
            .unwrap();
            migrate_v14(&conn).unwrap();
        }
        assert!(store.get_session_by_id("copy").is_err());
        assert_eq!(store.list_threads("real", None).unwrap().len(), 1);
        assert_eq!(store.get_session_by_id("lone").unwrap().repo_path, "/r");
    }

    #[test]
    fn v5_folds_branch_views_into_one_review() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(SCHEMA).unwrap();
        conn.execute_batch(MIGRATION_V2).unwrap();
        migrate_v3(&conn).unwrap();
        migrate_v4(&conn).unwrap();
        conn.pragma_update(None, "user_version", 4).unwrap();
        conn.execute_batch(
            "INSERT INTO review_sessions (id, repo_path, ref, scope, created_at) VALUES
               ('all', '/r', 'main', 'feat', 'x'), ('committed', '/r', 'main...HEAD', 'feat', 'x'),
               ('lone', '/r', 'dev', 'feat', 'x'), ('work', '/r', 'work', '', 'x');
             INSERT INTO reviews (id, session_id, state, created_at) VALUES ('r1', 'all', 'pending', 'x'), ('r2', 'committed', 'pending', 'x');
             INSERT INTO threads (id, session_id, file_path, side, start_line, end_line, status, created_at, updated_at, review_id) VALUES
               ('t1', 'all', 'a.rs', 'new', 1, 1, 'open', 'x', 'x', 'r1'),
               ('t2', 'committed', 'a.rs', 'new', 2, 2, 'open', 'x', 'x', NULL),
               ('t3', 'lone', 'a.rs', 'new', 3, 3, 'open', 'x', 'x', NULL),
               ('t4', 'work', 'a.rs', 'new', 4, 4, 'open', 'x', 'x', NULL);
             INSERT INTO comments (id, thread_id, author_type, author_name, body, created_at, pending, review_id)
               VALUES ('c1', 't1', 'user', 'You', 'draft', 'x', 1, 'r1');
             INSERT INTO viewed_files (session_id, file_path, content_hash) VALUES ('all', 'a.rs', 'h1'), ('all', 'b.rs', 'h2'), ('committed', 'a.rs', 'h3');",
        )
        .unwrap();

        let store = Store::init(conn).unwrap();
        assert!(store.get_session_by_id("all").is_err());
        let threads = store.list_threads("committed", None).unwrap();
        let views: Vec<_> = threads.iter().map(|t| (t.id.as_str(), t.view_ref.as_deref())).collect();
        assert_eq!(views, vec![("t1", Some("main")), ("t2", Some("main...HEAD"))]);
        assert_eq!(threads[0].review_id.as_deref(), Some("r2"));
        assert!(store.get_comment("c1").unwrap().pending);
        let viewed: Vec<_> = store.list_viewed("committed").unwrap().into_iter().map(|v| (v.file_path, v.content_hash)).collect();
        assert_eq!(viewed, vec![("a.rs".to_string(), "h3".to_string()), ("b.rs".to_string(), "h2".to_string())]);

        let lone = store.get_session_by_id("lone").unwrap();
        assert_eq!(lone.r#ref, "dev...HEAD");
        assert_eq!(store.list_threads("lone", None).unwrap()[0].view_ref.as_deref(), Some("dev"));
        assert_eq!(store.get_session_by_id("work").unwrap().r#ref, "work");
        assert_eq!(store.list_threads("work", None).unwrap()[0].view_ref.as_deref(), Some("work"));
    }

    fn git_in(dir: &Path, args: &[&str]) {
        let status = std::process::Command::new("git").args(args).current_dir(dir).status().unwrap();
        assert!(status.success(), "git {args:?}");
    }

    #[test]
    fn a_recreated_branch_starts_a_fresh_session() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path();
        git_in(repo, &["init", "-q", "-b", "main"]);
        git_in(repo, &["-c", "user.email=t@example.com", "-c", "user.name=T", "commit", "-q", "--allow-empty", "-m", "a"]);
        git_in(repo, &["checkout", "-q", "-b", "feat"]);
        let path = repo.to_str().unwrap();
        let store = Store::init(Connection::open_in_memory().unwrap()).unwrap();

        let first = store.get_or_create_session(path, "work").unwrap();
        assert_eq!(store.get_or_create_session(path, "work").unwrap().id, first.id);

        store
            .conn()
            .unwrap()
            .execute("UPDATE review_sessions SET created_at = '2000-01-01T00:00:00.000Z' WHERE id = ?1", [&first.id])
            .unwrap();
        git_in(repo, &["checkout", "-q", "main"]);
        git_in(repo, &["branch", "-q", "-D", "feat"]);
        git_in(repo, &["checkout", "-q", "-b", "feat"]);

        let second = store.get_or_create_session(path, "work").unwrap();
        assert_ne!(second.id, first.id);
        assert_eq!(second.scope, "feat");
        assert!(store.get_session_by_id(&first.id).unwrap().scope.starts_with("feat (before "));
    }

    fn repo_with_feat() -> tempfile::TempDir {
        let tmp = tempfile::tempdir().unwrap();
        git_in(tmp.path(), &["init", "-q", "-b", "main"]);
        git_in(tmp.path(), &["-c", "user.email=t@example.com", "-c", "user.name=T", "commit", "-q", "--allow-empty", "-m", "a"]);
        git_in(tmp.path(), &["checkout", "-q", "-b", "feat"]);
        tmp
    }

    #[test]
    fn a_branch_keeps_its_review_when_it_is_not_checked_out() {
        let tmp = repo_with_feat();
        let path = tmp.path().to_str().unwrap();
        let store = Store::init(Connection::open_in_memory().unwrap()).unwrap();
        let checked_out = store.get_or_create_session(path, "main").unwrap();

        git_in(tmp.path(), &["checkout", "-q", "main"]);
        let named = store.get_or_create_session(path, "main...feat").unwrap();
        assert_eq!(named.id, checked_out.id);
        assert_eq!(named.r#ref, "main...feat");
        assert_ne!(store.get_or_create_session(path, "main...HEAD").unwrap().id, checked_out.id);
        assert_eq!(store.get_or_create_session(path, "main...v1").unwrap().scope, "");
        assert_eq!(store.get_or_create_session(path, "HEAD...feat").unwrap().scope, "main");
    }

    #[test]
    fn a_separate_review_of_a_named_branch_joins_the_branchs_own() {
        let tmp = repo_with_feat();
        let path = tmp.path().to_str().unwrap();
        let insert = |store: &Store, id: &str, r#ref: &str, scope: &str| {
            let conn = store.conn().unwrap();
            conn.execute(
                "INSERT INTO review_sessions (id, repo_path, ref, scope, created_at) VALUES (?1, ?2, ?3, ?4, '2999-01-01T00:00:00.000Z')",
                params![id, path, r#ref, scope],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO threads (id, session_id, file_path, side, start_line, end_line, status, created_at, updated_at)
                   VALUES ('t-' || ?1, ?1, 'a.rs', 'new', 1, 1, 'open', 'x', 'x')",
                [id],
            )
            .unwrap();
        };

        let alone = Store::init(Connection::open_in_memory().unwrap()).unwrap();
        insert(&alone, "named", "main...feat", "");
        let session = alone.get_or_create_session(path, "main").unwrap();
        assert_eq!(alone.list_threads(&session.id, None).unwrap().len(), 1);

        let both = Store::init(Connection::open_in_memory().unwrap()).unwrap();
        insert(&both, "named", "main...feat", "");
        insert(&both, "own", "main...HEAD", "feat");
        assert_eq!(both.get_or_create_session(path, "main...feat").unwrap().id, "own");
        assert_eq!(both.list_threads("own", None).unwrap().len(), 2);
        assert!(both.get_session_by_id("named").is_err());

        let guides = Store::init(Connection::open_in_memory().unwrap()).unwrap();
        for (id, r#ref, scope) in [("named", "main...feat", ""), ("own", "main...HEAD", "feat")] {
            insert(&guides, id, r#ref, scope);
            guides
                .conn()
                .unwrap()
                .execute(
                    "INSERT INTO guides (session_id, ref, fingerprint, agent_name, content_json, created_at)
                       VALUES (?1, ?2, ?1, 'a', '{\"summary\":\"s\",\"chapters\":[]}', 'x')",
                    [id, r#ref],
                )
                .unwrap();
        }
        guides.get_or_create_session(path, "main").unwrap();
        assert_eq!(guides.get_guide("own").unwrap().unwrap().fingerprint, "own");
        assert!(guides.get_guide("named").unwrap().is_none());
        assert_eq!(guides.list_threads("own", None).unwrap().len(), 2);
    }

}
