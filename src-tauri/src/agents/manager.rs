use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::Mutex;

use crate::core::store::Store;
use crate::core::types::{ReviewSession, ReviewState};
use crate::core::{AppError, Result};

use crate::agents::backend::ReviewBackend;
use crate::agents::bridge::{self, McpBridge};
use crate::agents::chats;
use crate::agents::core_backend::CoreBackend;
use crate::agents::detect::{self, AgentKind, DetectedAgent};
use crate::agents::prompts;
use crate::agents::session::{self, AgentSession, EventSink, PermissionBroker, SessionConfig};
use crate::agents::tools::Binding;
use crate::agents::repo_lock::{Access, RepoLocks};
use crate::agents::types::*;

pub use crate::agents::bridge::ThreadsChangedHook;

const DETECT_TTL: Duration = Duration::from_secs(30);
const DEFAULT_REF: &str = "work";

struct Runtime {
    session: AgentSession,
    token: String,
    edit_rejected: Arc<std::sync::atomic::AtomicBool>,
    /// The other projects the session was started with; a run asking for different ones restarts it.
    dirs: Vec<PathBuf>,
    cwd: PathBuf,
    project_settings: bool,
}

struct ReviewCopy {
    dir: PathBuf,
    fork: bool,
}

type Slot = Arc<Mutex<Option<Arc<Runtime>>>>;

struct DetectCache {
    at: Instant,
    custom_paths: HashMap<String, String>,
    agents: Vec<DetectedAgent>,
}

pub type ForkCheck = Arc<dyn Fn(String) -> crate::agents::backend::BoxFut<'static, bool> + Send + Sync>;

pub struct AgentManager {
    store: Arc<Store>,
    data_dir: PathBuf,
    mcp_binary: PathBuf,
    backend: Arc<dyn ReviewBackend>,
    bridge: Arc<McpBridge>,
    broker: Arc<PermissionBroker>,
    fork_check: std::sync::RwLock<Option<ForkCheck>>,
    detected: Mutex<Option<DetectCache>>,
    runtimes: std::sync::Mutex<HashMap<String, Slot>>,
    catalogs: Mutex<HashMap<String, ModelCatalog>>,
    probes: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    working: Arc<AtomicUsize>,
    repo_locks: RepoLocks,
}

impl AgentManager {
    pub fn new(store: Arc<Store>, data_dir: PathBuf, mcp_binary: PathBuf) -> Self {
        let backend: Arc<dyn ReviewBackend> = Arc::new(CoreBackend::new(store.clone()));
        Self::with_backend(store, &data_dir, mcp_binary, backend)
    }

    pub fn with_backend(
        store: Arc<Store>,
        data_dir: &std::path::Path,
        mcp_binary: PathBuf,
        backend: Arc<dyn ReviewBackend>,
    ) -> Self {
        if let Err(e) = chats::init(&store) {
            tracing::error!("agents: failed to init chat tables: {e}");
        }
        let bridge = McpBridge::new(bridge::socket_path_for(data_dir), backend.clone());
        Self {
            store,
            data_dir: data_dir.to_path_buf(),
            mcp_binary,
            backend,
            bridge,
            broker: Arc::new(PermissionBroker::default()),
            fork_check: std::sync::RwLock::new(None),
            detected: Mutex::new(None),
            runtimes: std::sync::Mutex::new(HashMap::new()),
            catalogs: Mutex::new(HashMap::new()),
            probes: Mutex::new(HashMap::new()),
            working: Arc::new(AtomicUsize::new(0)),
            repo_locks: RepoLocks::default(),
        }
    }

    /// Starts the MCP socket at launch, so terminal agents can reach the app before any in-app run, and applies
    /// Allow terminal agents.
    pub async fn start_bridge(&self) -> Result<()> {
        let allowed = self.store.get_setting(crate::agents::terminal::TERMINAL_SETTING)?.as_deref() == Some("1");
        self.bridge.set_terminal_allowed(allowed);
        self.bridge.ensure_started().await
    }

    pub fn set_terminal_allowed(&self, allowed: bool) -> Result<()> {
        self.store.set_setting(crate::agents::terminal::TERMINAL_SETTING, if allowed { "1" } else { "0" })?;
        self.bridge.set_terminal_allowed(allowed);
        Ok(())
    }

    pub fn terminal_allowed(&self) -> bool {
        self.store.get_setting(crate::agents::terminal::TERMINAL_SETTING).ok().flatten().as_deref() == Some("1")
    }

    pub fn socket_path(&self) -> &std::path::Path {
        self.bridge.socket_path()
    }

    pub fn mcp_binary(&self) -> &std::path::Path {
        &self.mcp_binary
    }

    /// Desktop registers a hook that emits `threads-changed { sessionId }` when MCP tool calls mutate threads.
    pub fn on_threads_changed(&self, hook: ThreadsChangedHook) {
        self.bridge.set_hook(hook);
    }

    pub fn on_fork_check(&self, check: ForkCheck) {
        if let Ok(mut slot) = self.fork_check.write() {
            *slot = Some(check);
        }
    }

    async fn untrusted_checkout(&self, repo_path: &str) -> bool {
        let check = self.fork_check.read().ok().and_then(|check| check.clone());
        match check {
            Some(check) => check(repo_path.to_string()).await.unwrap_or(true),
            None => crate::github::service::untrusted_checkout(&self.store, repo_path).await,
        }
    }

    pub fn on_refresh_pr(&self, refresher: bridge::PrRefresher) {
        self.bridge.set_pr_refresher(refresher);
    }

    /// `agent.<id>.path` settings (Settings → custom binary path) for the enabled agents.
    async fn custom_paths(&self) -> HashMap<String, String> {
        let store = self.store.clone();
        blocking(move || {
            let mut out = HashMap::new();
            for kind in AgentKind::ENABLED {
                if let Some(path) = store.get_setting(&kind.path_setting_key())? {
                    if !path.trim().is_empty() {
                        out.insert(kind.id().to_string(), path);
                    }
                }
            }
            Ok(out)
        })
        .await
        .unwrap_or_default()
    }

    async fn detected_agents(&self, force: bool) -> Vec<DetectedAgent> {
        let custom_paths = self.custom_paths().await;
        let mut cache = self.detected.lock().await;
        if let Some(c) = cache.as_ref() {
            if !force && c.at.elapsed() < DETECT_TTL && c.custom_paths == custom_paths {
                return c.agents.clone();
            }
        }
        let agents = detect::detect_all(&custom_paths).await;
        *cache = Some(DetectCache {
            at: Instant::now(),
            custom_paths,
            agents: agents.clone(),
        });
        agents
    }

    async fn permission_setting(&self) -> crate::agents::policy::PermissionSetting {
        let store = self.store.clone();
        let value = blocking(move || store.get_setting(crate::agents::policy::PERMISSIONS_SETTING))
            .await
            .ok()
            .flatten();
        crate::agents::policy::PermissionSetting::parse(value.as_deref())
    }

    /// `refresh` bypasses the 30s detection cache (Settings → Re-detect).
    pub async fn list_agents(&self, refresh: bool) -> Result<Vec<AgentInfo>> {
        Ok(self
            .detected_agents(refresh)
            .await
            .into_iter()
            .map(|a| a.info)
            .collect())
    }

    /// The models an agent offers. Read from a throwaway agent session once, then kept in the
    /// settings store; `refresh` asks the agent again (new releases, an agent update).
    pub async fn model_catalog(&self, agent_id: &str, refresh: bool) -> Result<Option<ModelCatalog>> {
        let Some(kind) = AgentKind::from_id(agent_id).filter(|k| k.is_enabled()) else {
            return Err(AppError::not_found(format!("unknown agent `{agent_id}`")));
        };
        if !refresh {
            if let Some(catalog) = self.known_catalog(kind).await? {
                return Ok(Some(catalog));
            }
        }
        let probe = self.probes.lock().await.entry(kind.id().to_string()).or_default().clone();
        let _probing = probe.lock().await;
        if !refresh {
            if let Some(catalog) = self.catalogs.lock().await.get(kind.id()) {
                return Ok(Some(catalog.clone()));
            }
        }
        let detected = self.detected_agents(refresh).await.into_iter().find(|a| a.kind == kind);
        let Some(launch) = detected.as_ref().and_then(|a| a.launch.clone()) else {
            return Err(AppError::new(
                "agent_not_installed",
                format!("{} is not installed", kind.display_name()),
            ));
        };
        if detected.as_ref().and_then(|a| a.info.authenticated) == Some(false) {
            return Err(AppError::new(
                "agent_auth_required",
                format!("{} is not signed in", kind.display_name()),
            ));
        }
        let Some(catalog) = session::probe_models(kind, launch, std::env::temp_dir()).await? else {
            return Ok(None);
        };
        let (store, json) = (
            self.store.clone(),
            serde_json::to_string(&catalog).map_err(|e| AppError::internal(e.to_string()))?,
        );
        blocking(move || store.set_setting(&kind.models_setting_key(), &json)).await?;
        self.catalogs.lock().await.insert(kind.id().to_string(), catalog.clone());
        Ok(Some(catalog))
    }

    async fn known_catalog(&self, kind: AgentKind) -> Result<Option<ModelCatalog>> {
        if let Some(catalog) = self.catalogs.lock().await.get(kind.id()) {
            return Ok(Some(catalog.clone()));
        }
        let store = self.store.clone();
        let saved = blocking(move || store.get_setting(&kind.models_setting_key())).await?;
        let Some(catalog) = saved.and_then(|json| serde_json::from_str::<ModelCatalog>(&json).ok()) else {
            return Ok(None);
        };
        self.catalogs.lock().await.insert(kind.id().to_string(), catalog.clone());
        Ok(Some(catalog))
    }

    /// Drops the in-memory model lists (the stored copies are settings, cleared separately).
    pub async fn forget_model_catalog(&self) {
        self.catalogs.lock().await.clear();
    }

    pub async fn start_chat(&self, input: StartChat) -> Result<Chat> {
        let Some(kind) = AgentKind::from_id(&input.agent_id).filter(|k| k.is_enabled()) else {
            return Err(AppError::not_found(format!(
                "unknown agent `{}`",
                input.agent_id
            )));
        };
        let title = input
            .title
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| format!("{} chat", kind.display_name()));
        let store = self.store.clone();
        blocking(move || {
            chats::insert(
                &store,
                &input.repo_path,
                kind.id(),
                input.mode,
                input.kind,
                &title,
                &input.session_id,
            )
        })
        .await
    }

    pub async fn list_chats(&self, repo_path: &str, r#ref: Option<String>) -> Result<Vec<Chat>> {
        let (store, repo) = (self.store.clone(), repo_path.to_string());
        blocking(move || chats::list(&store, &repo, r#ref.as_deref())).await
    }

    pub async fn get_chat_messages(&self, chat_id: &str) -> Result<Vec<ChatMessage>> {
        let (store, id) = (self.store.clone(), chat_id.to_string());
        blocking(move || {
            chats::get(&store, &id)?;
            chats::messages(&store, &id)
        })
        .await
    }

    fn slot(&self, chat_id: &str) -> Slot {
        let Ok(mut map) = self.runtimes.lock() else {
            return Arc::new(Mutex::new(None));
        };
        map.entry(chat_id.to_string()).or_default().clone()
    }

    fn existing_runtime(&self, chat_id: &str) -> Option<Slot> {
        self.runtimes
            .lock()
            .ok()
            .and_then(|m| m.get(chat_id).cloned())
    }

    async fn binding_session(
        &self,
        rec: &chats::ChatRecord,
        action: &AgentAction,
    ) -> Result<(String, String)> {
        let action_ref = match action {
            AgentAction::Review { r#ref, .. }
            | AgentAction::Summarize { r#ref }
            | AgentAction::Guide { r#ref, .. } => {
                Some(r#ref.clone())
            }
            _ => None,
        };
        if let Some(r) = action_ref {
            let session = self
                .backend
                .get_or_create_session(&rec.chat.repo_path, &r)
                .await?;
            return self.bind_session(rec, session).await;
        }
        let target_session = match action {
            AgentAction::Thread { thread_id } => {
                let thread = self.backend.get_thread(thread_id).await?;
                if thread.pending {
                    return Err(AppError::invalid(
                        "the thread is still pending; submit the review first",
                    ));
                }
                Some((thread.session_id, thread.view_ref))
            }
            AgentAction::ReviewFeedback { review_id } => {
                let review = self.backend.get_review(review_id).await?;
                if review.state != ReviewState::Submitted {
                    return Err(AppError::invalid("submit the review before sending it to the agent"));
                }
                Some((review.session_id, None))
            }
            _ => None,
        };
        if let Some((sid, view_ref)) = target_session {
            let mut session = self.backend.session(&sid).await?;
            if session.repo_path != rec.chat.repo_path {
                return Err(AppError::invalid("the thread belongs to another repository"));
            }
            if let Some(view_ref) = view_ref {
                session.r#ref = view_ref;
            }
            return self.bind_session(rec, session).await;
        }
        if let Some(sid) = &rec.review_session_id {
            if let Ok(session) = self.backend.session(sid).await {
                return Ok((session.id, session.r#ref));
            }
        }
        let session = self
            .backend
            .get_or_create_session(&rec.chat.repo_path, DEFAULT_REF)
            .await?;
        Ok((session.id, session.r#ref))
    }

    async fn bind_session(
        &self,
        rec: &chats::ChatRecord,
        session: ReviewSession,
    ) -> Result<(String, String)> {
        let (store, chat_id, sid) = (self.store.clone(), rec.chat.id.clone(), session.id.clone());
        blocking(move || chats::set_review_session(&store, &chat_id, &sid)).await?;
        Ok((session.id, session.r#ref))
    }

    /// The review's path filter, keeping only files that are really in the diff.
    async fn review_paths(&self, repo_path: &str, session_ref: &str, action: &AgentAction) -> Result<Vec<String>> {
        let AgentAction::Review { paths, .. } = action else {
            return Ok(Vec::new());
        };
        let wanted: Vec<&str> = paths.iter().map(|p| p.trim()).filter(|p| !p.is_empty()).collect();
        if wanted.is_empty() {
            return Ok(Vec::new());
        }
        let diff = self.backend.diff(repo_path, session_ref).await?;
        let kept: Vec<String> = wanted
            .into_iter()
            .filter(|p| diff.files.iter().any(|f| f.path == *p))
            .map(String::from)
            .collect();
        if kept.is_empty() {
            return Err(AppError::invalid("none of the selected files are in this diff"));
        }
        Ok(kept)
    }

    /// A guide run gets the diff in the prompt when it is small enough (on failure the agent reads it with `get_diff`),
    /// and the files outside the diff that import changed ones.
    async fn guide_extras(&self, repo_path: &str, session_ref: &str, action: &AgentAction) -> Option<String> {
        if !matches!(action, AgentAction::Guide { .. }) {
            return None;
        }
        let diff = self.backend.diff(repo_path, session_ref).await.ok()?;
        let changed: Vec<String> = diff
            .files
            .iter()
            .flat_map(|f| std::iter::once(f.path.clone()).chain(f.old_path.clone()))
            .collect();
        let repo = repo_path.to_string();
        let importers = blocking(move || crate::core::scan::outside_importers(Path::new(&repo), &changed))
            .await
            .unwrap_or_default();
        let sections: Vec<String> = [crate::agents::tools::guide_inline_diff(&diff), crate::agents::tools::guide_importers(&importers)]
            .into_iter()
            .flatten()
            .collect();
        if sections.is_empty() {
            return None;
        }
        Some(sections.concat())
    }

    async fn review_brief(&self, action: &AgentAction) -> Result<Option<prompts::ReviewBrief>> {
        let AgentAction::ReviewFeedback { review_id } = action else {
            return Ok(None);
        };
        let review = self.backend.get_review(review_id).await?;
        Ok(Some(prompts::ReviewBrief {
            body: review.body,
            verdict: review.verdict,
            thread_ids: review.thread_ids,
        }))
    }

    async fn runtime(&self, rec: &chats::ChatRecord, mut binding: Binding, dirs: Vec<PathBuf>, cwd: PathBuf, project_settings: bool) -> Result<Arc<Runtime>> {
        let slot = self.slot(&rec.chat.id);
        let mut guard = slot.lock().await;
        if let Some(rt) = guard.as_ref() {
            if rt.session.is_alive() && rt.dirs == dirs && rt.cwd == cwd && rt.project_settings == project_settings {
                binding.edit_rejected = rt.edit_rejected.clone();
                self.bridge.update(&rt.token, |b| *b = binding);
                return Ok(rt.clone());
            }
            self.bridge.unregister(&rt.token);
            rt.session.close().await;
        }
        *guard = None;

        let Some(kind) = AgentKind::from_id(&rec.chat.agent_id) else {
            return Err(AppError::not_found(format!(
                "unknown agent `{}`",
                rec.chat.agent_id
            )));
        };
        let agents = self.detected_agents(false).await;
        let detected = agents.into_iter().find(|a| a.kind == kind);
        let Some(detected) = detected else {
            return Err(AppError::new(
                "agent_not_installed",
                format!("{} is not installed", kind.display_name()),
            ));
        };
        let Some(launch) = detected.launch.clone() else {
            let note = detected.info.note.unwrap_or_else(|| "not installed".into());
            return Err(AppError::new(
                "agent_not_installed",
                format!("{}: {note}", kind.display_name()),
            ));
        };
        if detected.info.authenticated == Some(false) {
            let note = detected.info.note.unwrap_or_default();
            return Err(AppError::new(
                "agent_auth_required",
                format!("{} is not signed in. {note}", kind.display_name()),
            ));
        }
        if !self.mcp_binary.exists() {
            return Err(AppError::new(
                "agent_failed",
                format!("diffity-mcp not found at {}", self.mcp_binary.display()),
            ));
        }
        self.bridge.ensure_started().await?;

        let edit_rejected = binding.edit_rejected.clone();
        let token = self.bridge.register(binding);
        let started = AgentSession::start(SessionConfig {
            agent: kind,
            launch,
            project_settings,
            cwd: cwd.clone(),
            mode: rec.chat.mode,
            mcp_command: self.mcp_binary.clone(),
            mcp_args: vec![
                "--socket".into(),
                self.bridge.socket_path().to_string_lossy().into_owned(),
                "--token".into(),
                token.clone(),
            ],
            resume_session_id: rec.acp_session_id.clone(),
            broker: self.broker.clone(),
            edit_rejected: edit_rejected.clone(),
            additional_dirs: dirs.clone(),
            data_dir: self.data_dir.clone(),
        })
        .await;
        let session = match started {
            Ok(s) => s,
            Err(e) => {
                self.bridge.unregister(&token);
                if e.code == "agent_auth_required" {
                    *self.detected.lock().await = None;
                }
                return Err(e);
            }
        };
        if rec.acp_session_id.as_deref() != Some(session.session_id()) {
            let (store, chat_id, acp) = (
                self.store.clone(),
                rec.chat.id.clone(),
                session.session_id().to_string(),
            );
            blocking(move || chats::set_acp_session(&store, &chat_id, &acp)).await?;
        }
        let rt = Arc::new(Runtime {
            session,
            token,
            edit_rejected,
            dirs,
            cwd,
            project_settings,
        });
        *guard = Some(rt.clone());
        Ok(rt)
    }

    /// How a turn uses the project's checked-out code (see `repo_lock`): None for a read-only turn on code that isn't
    /// checked out (another branch or pull request), which can't get in anyone's way.
    async fn turn_access(&self, rec: &chats::ChatRecord, session_ref: &str) -> Option<Access> {
        if crate::agents::policy::can_write_files(rec.chat.mode) {
            return Some(Access::Write);
        }
        if prompts::shows_working_copy(session_ref) || session_ref == "staged" {
            return Some(Access::Read);
        }
        let (repo, r) = (rec.chat.repo_path.clone(), session_ref.to_string());
        let checked_out = blocking(move || crate::core::diff::in_checkout(Path::new(&repo), &r)).await.unwrap_or(true);
        checked_out.then_some(Access::Read)
    }

    async fn review_copy(&self, rec: &chats::ChatRecord, session_ref: &str) -> Option<ReviewCopy> {
        if crate::agents::policy::can_write_files(rec.chat.mode) {
            return None;
        }
        let number = crate::core::review_copy::viewed_pr_number(session_ref)?;
        let (repo, r) = (rec.chat.repo_path.clone(), session_ref.to_string());
        let checked_out = blocking(move || crate::core::diff::in_checkout(Path::new(&repo), &r)).await.unwrap_or(false);
        if checked_out {
            return None;
        }
        let root = crate::core::review_copy::root(&self.data_dir);
        let dir = crate::core::review_copy::path_for(&root, Path::new(&rec.chat.repo_path), number);
        let key = crate::github::service::pr_fork_key(&rec.chat.repo_path, number);
        let fork = self.store.get_setting(&key).ok().flatten().as_deref() != Some("0");
        Some(ReviewCopy { dir, fork })
    }

    async fn prepare_copy(
        &self,
        rec: &chats::ChatRecord,
        chat_id: &str,
        session_ref: &str,
        copy: &ReviewCopy,
        on_event: &(dyn Fn(AgentEvent) + Send + Sync),
    ) -> Result<Option<crate::agents::repo_lock::RepoTurn>> {
        let number = crate::core::review_copy::viewed_pr_number(session_ref).unwrap_or_default();
        let repo = PathBuf::from(&rec.chat.repo_path);
        let sha = {
            let repo = repo.clone();
            blocking(move || crate::core::review_copy::pr_sha(&repo, number)).await?
        };
        let key = copy.dir.to_string_lossy().into_owned();
        let Some(read) = self.repo_locks.acquire(&key, chat_id, Access::Read, || on_event(AgentEvent::Waiting)).await else {
            return Ok(None);
        };
        let current = {
            let dir = copy.dir.clone();
            blocking(move || Ok(crate::core::review_copy::copy_sha(&dir))).await?
        };
        if current.as_deref() == Some(sha.as_str()) {
            crate::core::review_copy::mark_used(&copy.dir);
            return Ok(Some(read));
        }
        drop(read);
        let Some(write) = self.repo_locks.acquire(&key, chat_id, Access::Write, || on_event(AgentEvent::Waiting)).await else {
            return Ok(None);
        };
        on_event(AgentEvent::Preparing);
        let root = crate::core::review_copy::root(&self.data_dir);
        let dir = copy.dir.clone();
        blocking(move || crate::core::review_copy::ensure(&repo, &root, &dir, &sha)).await?;
        crate::core::review_copy::mark_used(&copy.dir);
        Ok(Some(write.downgrade()))
    }

    async fn stop_runtimes_in(&self, dir: &Path) {
        let slots: Vec<(String, Slot)> = match self.runtimes.lock() {
            Ok(map) => map.iter().map(|(id, slot)| (id.clone(), slot.clone())).collect(),
            Err(_) => return,
        };
        for (_, slot) in slots {
            let rt = {
                let mut guard = slot.lock().await;
                match guard.as_ref() {
                    Some(rt) if rt.cwd == dir => guard.take(),
                    _ => None,
                }
            };
            if let Some(rt) = rt {
                self.bridge.unregister(&rt.token);
                rt.session.close().await;
            }
        }
    }

    pub fn try_hold_repo(&self, repo_path: &str) -> Option<crate::agents::repo_lock::RepoTurn> {
        self.repo_locks.try_write(repo_path)
    }

    pub async fn close_review_copy(&self, repo_path: &str, number: u64) -> Result<crate::agents::repo_lock::RepoTurn> {
        let root = crate::core::review_copy::root(&self.data_dir);
        let dir = crate::core::review_copy::path_for(&root, Path::new(repo_path), number);
        let key = dir.to_string_lossy().into_owned();
        let Some(turn) = self.repo_locks.try_write(&key) else {
            return Err(AppError::new("busy", "An agent is still reviewing this pull request. Stop it first, then close the review."));
        };
        self.stop_runtimes_in(&dir).await;
        let repo = PathBuf::from(repo_path);
        blocking(move || {
            crate::core::review_copy::remove(&repo, &root, &dir)?;
            let _ = std::fs::remove_file(dir.with_extension("used"));
            Ok(())
        })
        .await?;
        Ok(turn)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn send_prompt(
        &self,
        chat_id: &str,
        text: String,
        context: Vec<ContextChip>,
        sent_as: Option<SentAs>,
        earlier: Vec<EarlierRun>,
        action: AgentAction,
        model: RunModel,
        projects: Vec<LinkedProject>,
        on_event: Box<dyn Fn(AgentEvent) + Send + Sync>,
    ) -> Result<()> {
        let (store, id) = (self.store.clone(), chat_id.to_string());
        let rec = blocking(move || chats::get(&store, &id)).await?;
        let repo = rec.chat.repo_path.clone();
        let projects = blocking(move || Ok(readable_projects(Path::new(&repo), projects))).await?;
        let kind = AgentKind::from_id(&rec.chat.agent_id);
        let (session_id, session_ref) = self.binding_session(&rec, &action).await?;
        let copy = self.review_copy(&rec, &session_ref).await;
        let fork_checkout = copy.is_none() && self.untrusted_checkout(&rec.chat.repo_path).await;
        let fork_code = fork_checkout || copy.as_ref().is_some_and(|c| c.fork);
        if kind == Some(AgentKind::Codex) && fork_code {
            return Err(AppError::invalid(
                "Codex can't work on code from a fork: it would load the fork's own .codex/config.toml, which can run commands on your computer. Use Claude, OpenCode or Pi for this pull request.",
            ));
        }
        if kind == Some(AgentKind::Antigravity) && fork_code && crate::agents::policy::can_write_files(rec.chat.mode) {
            return Err(AppError::invalid(
                "Antigravity can't edit code from a fork: it would load the fork's own .agents folder, which can run commands on your computer. It can still review it. To make changes, use Claude, OpenCode or Pi.",
            ));
        }
        let _copy_turn = match &copy {
            Some(copy) => match self.prepare_copy(&rec, chat_id, &session_ref, copy, &on_event).await {
                Ok(Some(turn)) => Some(turn),
                Ok(None) => {
                    on_event(AgentEvent::Done { stop_reason: "cancelled".into() });
                    return Ok(());
                }
                Err(e) => return Err(AppError::new(e.code.clone(), format!("Could not prepare a copy of the pull request for the agent: {}", e.message))),
            },
            None => None,
        };
        let _turn = match self.turn_access(&rec, &session_ref).await {
            Some(access) => {
                let Some(turn) = self.repo_locks.acquire(&rec.chat.repo_path, chat_id, access, || on_event(AgentEvent::Waiting)).await else {
                    // Stopped before the agent saw it: kept in the chat, with a reply that says so.
                    let (store, id) = (self.store.clone(), chat_id.to_string());
                    let user = ChatMessageContent::User(UserMessageContent { text, context, model: Some(model), sent_as });
                    let stopped = ChatMessageContent::Agent(vec![AgentEvent::Done { stop_reason: "cancelled".into() }]);
                    blocking(move || {
                        chats::add_message(&store, &id, ChatRole::User, &user)?;
                        chats::add_message(&store, &id, ChatRole::Agent, &stopped)
                    })
                    .await?;
                    on_event(AgentEvent::Done { stop_reason: "cancelled".into() });
                    return Ok(());
                };
                Some(turn)
            }
            None => None,
        };
        let isolated = kind == Some(AgentKind::Antigravity) && !crate::agents::policy::can_write_files(rec.chat.mode);
        let review = self.review_brief(&action).await?;
        let extras = self.guide_extras(&rec.chat.repo_path, &session_ref, &action).await;
        let paths = self.review_paths(&rec.chat.repo_path, &session_ref, &action).await?;
        let binding = Binding {
            repo_path: rec.chat.repo_path.clone(),
            session_id,
            r#ref: session_ref.clone(),
            mode: rec.chat.mode,
            agent_name: kind
                .map(|k| k.display_name())
                .unwrap_or("Agent")
                .to_string(),
            edit_rejected: Default::default(),
            paths,
            work_dir: copy.as_ref().map(|c| c.dir.to_string_lossy().into_owned()),
            from_terminal: false,
            file_tools: isolated,
        };

        // The agent's session hasn't started yet, so it hasn't been told what it is here.
        let first_turn = rec.acp_session_id.is_none();
        let prompt = prompts::build_prompt(
            Path::new(&rec.chat.repo_path),
            rec.chat.mode,
            &action,
            &session_ref,
            first_turn,
            &text,
            &context,
            review.as_ref(),
        );
        if prompt.trim().is_empty() {
            return Err(AppError::invalid("prompt is empty"));
        }
        let prompt = match sent_as {
            Some(sent_as) => format!("{}\n\n{prompt}", prompts::sent_as_note(sent_as)),
            None => prompt,
        };
        let prompt = match prompts::earlier_runs_note(&earlier) {
            Some(note) => format!("{note}\n\n{prompt}"),
            None => prompt,
        };
        let prompt = match extras {
            Some(section) => format!("{prompt}\n{section}"),
            None => prompt,
        };
        let access = prompts::LinkAccess::for_run(rec.chat.mode, &action);
        let prompt = format!("{prompt}{}", prompts::linked_projects(&projects, access));
        let prompt = if first_turn && (kind == Some(AgentKind::OpenCode) || (isolated && copy.is_none())) {
            let repo = rec.chat.repo_path.clone();
            let agents_md = blocking(move || Ok(read_agents_md(Path::new(&repo)))).await?;
            format!("{prompt}{}", prompts::project_instructions(&agents_md))
        } else {
            prompt
        };

        let prompt = match &copy {
            Some(copy) => {
                let dir = copy.dir.clone();
                let instructions = blocking(move || Ok(crate::core::review_copy::project_instructions(&dir))).await?;
                format!("{prompt}{}{}", prompts::REVIEW_COPY_NOTE, prompts::review_copy_instructions(&instructions))
            }
            None => prompt,
        };
        let dirs: Vec<PathBuf> = match &copy {
            Some(copy) if copy.fork => Vec::new(),
            _ => projects.iter().map(|project| PathBuf::from(&project.path)).collect(),
        };
        let cwd = copy.as_ref().map(|c| c.dir.clone()).unwrap_or_else(|| PathBuf::from(&rec.chat.repo_path));
        let prompt = if kind == Some(AgentKind::Antigravity) {
            format!("{}\n\n{prompt}", prompts::antigravity_note(&cwd, isolated))
        } else {
            prompt
        };
        let project_settings = copy.is_none() && !fork_checkout;
        let rt = self.runtime(&rec, binding, dirs, cwd, project_settings).await?;

        let user = ChatMessageContent::User(UserMessageContent {
            text: text.clone(),
            context,
            model: Some(model.clone()),
            sent_as,
        });
        let (store, id) = (self.store.clone(), chat_id.to_string());
        blocking(move || chats::add_message(&store, &id, ChatRole::User, &user)).await?;

        let sink: EventSink = Arc::from(on_event);
        let setting = self.permission_setting().await;
        let run = crate::agents::policy::run_permissions(rec.chat.mode, &action, setting).confined_if(fork_checkout);
        let run = match &copy {
            Some(copy) if copy.fork => crate::agents::policy::RunPermissions::ReadOnly,
            _ => run,
        };
        let events = {
            let _working = Working::start(self.working.clone());
            rt.session.prompt(prompt, run, model, sink).await?
        };

        let (store, id) = (self.store.clone(), chat_id.to_string());
        let content = ChatMessageContent::Agent(events);
        blocking(move || chats::add_message(&store, &id, ChatRole::Agent, &content)).await?;
        Ok(())
    }

    pub async fn cancel_prompt(&self, chat_id: &str) -> Result<()> {
        if self.repo_locks.cancel_wait(chat_id) {
            return Ok(());
        }
        let Some(slot) = self.existing_runtime(chat_id) else {
            return Ok(());
        };
        let rt = slot.lock().await.clone();
        if let Some(rt) = rt {
            rt.session.cancel();
        }
        Ok(())
    }

    pub async fn respond_permission(
        &self,
        request_id: &str,
        option_id: Option<String>,
        for_run: bool,
        skip_prompts: bool,
    ) -> Result<()> {
        if self.broker.respond(request_id, option_id, for_run, skip_prompts) {
            return Ok(());
        }
        Err(AppError::not_found(format!(
            "permission request {request_id} is no longer pending"
        )))
    }

    async fn stop_runtime(&self, chat_id: &str) {
        let slot = self
            .runtimes
            .lock()
            .ok()
            .and_then(|mut m| m.remove(chat_id));
        let Some(slot) = slot else {
            return;
        };
        let rt = slot.lock().await.take();
        if let Some(rt) = rt {
            self.bridge.unregister(&rt.token);
            rt.session.close().await;
        }
    }

    pub async fn delete_chat(&self, chat_id: &str) -> Result<()> {
        self.stop_runtime(chat_id).await;
        let (store, id) = (self.store.clone(), chat_id.to_string());
        blocking(move || chats::delete(&store, &id)).await
    }

    /// How many prompts and task setups are running right now, so quitting can warn before stopping them.
    pub fn working_count(&self) -> usize {
        self.working.load(Ordering::SeqCst)
    }

    /// Holds a slot in `working_count` until dropped, for work outside a prompt (a task's setup command).
    pub fn hold(&self) -> Working {
        Working::start(self.working.clone())
    }

    /// Kills every agent process. Call on app exit.
    pub async fn shutdown(&self) {
        let ids: Vec<String> = self
            .runtimes
            .lock()
            .map(|m| m.keys().cloned().collect())
            .unwrap_or_default();
        for id in ids {
            self.stop_runtime(&id).await;
        }
    }
}

/// Counts as work in progress while alive, so quitting asks first.
pub struct Working(Arc<AtomicUsize>);

impl Working {
    fn start(count: Arc<AtomicUsize>) -> Self {
        count.fetch_add(1, Ordering::SeqCst);
        Self(count)
    }
}

impl Drop for Working {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| AppError::internal(format!("task failed: {e}")))?
}

/// The linked projects that are real folders other than the repo itself, each once, with absolute resolved paths.
fn readable_projects(repo: &Path, projects: Vec<LinkedProject>) -> Vec<LinkedProject> {
    let repo = repo.canonicalize().unwrap_or_else(|_| repo.to_path_buf());
    let mut seen: Vec<PathBuf> = Vec::new();
    let mut kept = Vec::new();
    for mut project in projects {
        let path = Path::new(&project.path);
        if !path.is_absolute() {
            continue;
        }
        let Ok(real) = path.canonicalize() else {
            continue;
        };
        if !real.is_dir() || real == repo || seen.contains(&real) {
            continue;
        }
        project.path = real.to_string_lossy().into_owned();
        seen.push(real);
        kept.push(project);
    }
    kept
}

/// The repo's `AGENTS.md`, if it is a regular file: a symlink in a branch under review could point
/// at a secret elsewhere on disk, which would then go into the prompt.
fn read_agents_md(repo: &Path) -> String {
    let path = repo.join("AGENTS.md");
    match std::fs::symlink_metadata(&path) {
        Ok(meta) if meta.is_file() => std::fs::read_to_string(&path).unwrap_or_default(),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_only_real_folders_other_than_the_repo() {
        let root = tempfile::tempdir().unwrap();
        let repo = root.path().join("app");
        let web = root.path().join("web");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::create_dir_all(&web).unwrap();
        std::fs::write(root.path().join("file"), "").unwrap();
        let link = |path: &Path, reason| LinkedProject { path: path.to_string_lossy().into_owned(), name: "x".into(), reason };
        let kept = readable_projects(
            &repo,
            vec![
                link(&web, LinkReason::Group),
                link(&web, LinkReason::Mentioned),
                link(&repo, LinkReason::Mentioned),
                link(&root.path().join("missing"), LinkReason::Mentioned),
                link(&root.path().join("file"), LinkReason::Mentioned),
                link(Path::new("relative"), LinkReason::Mentioned),
            ],
        );
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].reason, LinkReason::Group);
        assert_eq!(PathBuf::from(&kept[0].path), web.canonicalize().unwrap());
    }

    #[test]
    fn reads_agents_md_but_not_through_a_symlink() {
        let repo = tempfile::tempdir().unwrap();
        assert_eq!(read_agents_md(repo.path()), "");
        std::fs::write(repo.path().join("AGENTS.md"), "Use tabs.").unwrap();
        assert_eq!(read_agents_md(repo.path()), "Use tabs.");

        let secret = repo.path().join("secret");
        std::fs::write(&secret, "private key").unwrap();
        std::fs::remove_file(repo.path().join("AGENTS.md")).unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&secret, repo.path().join("AGENTS.md")).unwrap();
            assert_eq!(read_agents_md(repo.path()), "");
        }
    }
}
