use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::core::store::Store;
use crate::core::task::PR_BRANCH_CONFIG;
use crate::core::types::{AuthorType, ReviewState, Thread, ThreadStatus};
use crate::core::{git, AppError, Result};
use serde_json::json;

use crate::github::auth::{self, CLIENT_ID_KEY, TOKEN_SOURCE_KEY};
use crate::github::db::{self, NewComment, NewRemoteThread};
use crate::github::gitcli;
use crate::github::graphql::*;
use crate::github::remote::{self, RepoSlug};
use crate::github::review::{self, PushCandidate, PushComment};
use crate::github::types::*;

struct FullThread {
    thread: RemoteThread,
    comments: Vec<RemoteComment>,
}

const MAX_MESSAGE_CHARS: usize = 4_000;
const REFRESH_INTERVAL: Duration = Duration::from_secs(30);

const DIFFITY_REPO: &str = "nilbuild/diffity";

pub struct GithubService {
    store: Arc<Store>,
    http: Http,
    token: Mutex<Option<String>>,
    login: Mutex<Option<String>>,
    thread_syncs: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    refreshes: Mutex<HashMap<(String, String), (Instant, PrRefresh)>>,
    refreshing: tokio::sync::Mutex<()>,
}

fn lock<T>(m: &Mutex<T>) -> Result<std::sync::MutexGuard<'_, T>> {
    m.lock().map_err(|_| AppError::internal("github state poisoned"))
}

impl GithubService {
    pub fn new(store: Arc<Store>) -> Self {
        Self {
            store,
            http: Http::new(),
            token: Mutex::new(None),
            login: Mutex::new(None),
            thread_syncs: Mutex::new(HashMap::new()),
            refreshes: Mutex::new(HashMap::new()),
            refreshing: tokio::sync::Mutex::new(()),
        }
    }

    async fn thread_sync(&self, repo_path: &str) -> Result<tokio::sync::OwnedMutexGuard<()>> {
        let gate = lock(&self.thread_syncs)?.entry(repo_path.to_string()).or_default().clone();
        Ok(gate.lock_owned().await)
    }

    fn client_id(&self) -> Option<String> {
        if let Ok(id) = std::env::var(CLIENT_ID_KEY) {
            if !id.trim().is_empty() {
                return Some(id.trim().to_string());
            }
        }
        db::get_setting(&self.store, CLIENT_ID_KEY)
            .ok()
            .flatten()
            .filter(|s| !s.trim().is_empty())
    }

    async fn token(&self) -> Result<Option<String>> {
        if let Some(token) = lock(&self.token)?.clone() {
            return Ok(Some(token));
        }
        // A token imported from `gh` is re-read from `gh auth token` instead of being copied into the
        // keychain: gh stays the source of truth (rotation, logout) and dev rebuilds don't hit keychain
        // access prompts (their ad-hoc signature changes on every build).
        let token = if self.token_source().as_deref() == Some("gh") {
            auth::gh_auth_token().await.ok()
        } else {
            match auth::keychain_read().await {
                Ok(token) => token,
                Err(e) => {
                    tracing::warn!("github: keychain read failed: {}", e.message);
                    None
                }
            }
        };
        *lock(&self.token)? = token.clone();
        Ok(token)
    }

    async fn require_token(&self) -> Result<String> {
        self.token()
            .await?
            .ok_or_else(|| AppError::new("unauthenticated", "Not signed in to GitHub"))
    }

    fn token_source(&self) -> Option<String> {
        db::get_setting(&self.store, TOKEN_SOURCE_KEY).ok().flatten()
    }

    async fn store_token(&self, token: &str, source: &str) -> Result<GithubAuthStatus> {
        let login = self.http.get_login(token).await?;
        if source != "gh" {
            auth::keychain_write(token.to_string()).await?;
        }
        db::set_setting(&self.store, TOKEN_SOURCE_KEY, source)?;
        *lock(&self.token)? = Some(token.to_string());
        *lock(&self.login)? = Some(login.clone());
        Ok(self.status_with(Some(login)))
    }

    fn status_with(&self, login: Option<String>) -> GithubAuthStatus {
        let source = login.as_ref().map(|_| match db::get_setting(&self.store, TOKEN_SOURCE_KEY) {
            Ok(Some(s)) if s == "gh" => AuthSource::Gh,
            _ => AuthSource::Keychain,
        });
        GithubAuthStatus {
            authenticated: login.is_some(),
            login,
            source,
            device_flow_available: self.client_id().is_some(),
        }
    }

    pub async fn auth_status(&self) -> Result<GithubAuthStatus> {
        let Some(token) = self.token().await? else {
            return Ok(self.status_with(None));
        };
        if let Some(login) = lock(&self.login)?.clone() {
            return Ok(self.status_with(Some(login)));
        }
        match self.http.get_login(&token).await {
            Ok(login) => {
                *lock(&self.login)? = Some(login.clone());
                Ok(self.status_with(Some(login)))
            }
            Err(e) if e.code == "unauthorized" => Ok(self.status_with(None)),
            Err(e) => Err(e),
        }
    }

    pub async fn import_gh_token(&self) -> Result<GithubAuthStatus> {
        let token = auth::gh_auth_token().await?;
        self.store_token(&token, "gh").await
    }

    pub async fn set_token(&self, token: String) -> Result<GithubAuthStatus> {
        let token = token.trim().to_string();
        if token.is_empty() {
            return Err(AppError::invalid("token is empty"));
        }
        self.store_token(&token, "keychain").await
    }

    pub async fn device_start(&self) -> Result<DeviceCode> {
        let client_id = self
            .client_id()
            .ok_or_else(|| AppError::new("device_flow_unavailable", "DIFFITY_GITHUB_CLIENT_ID is not set"))?;
        auth::device_start(&self.http, &client_id).await
    }

    pub async fn device_poll(&self, device_code: String) -> Result<GithubAuthStatus> {
        let client_id = self
            .client_id()
            .ok_or_else(|| AppError::new("device_flow_unavailable", "DIFFITY_GITHUB_CLIENT_ID is not set"))?;
        let token = auth::device_poll(&self.http, &client_id, &device_code).await?;
        self.store_token(&token, "keychain").await
    }

    pub async fn logout(&self) -> Result<()> {
        if self.token_source().as_deref() != Some("gh") {
            auth::keychain_delete().await?;
        }
        db::delete_setting(&self.store, TOKEN_SOURCE_KEY)?;
        *lock(&self.token)? = None;
        *lock(&self.login)? = None;
        Ok(())
    }

    pub async fn git_fetch(&self, repo_path: &str) -> Result<GitOpResult> {
        let out = gitcli::run(repo_path, &["fetch", "--prune"]).await?;
        Ok(GitOpResult {
            ok: out.ok,
            output: out.output,
        })
    }

    pub async fn git_pull(&self, repo_path: &str) -> Result<GitOpResult> {
        gitcli::ensure_clean(repo_path, "pulling").await?;
        let out = gitcli::run(repo_path, &["pull", "--ff-only"]).await?;
        Ok(GitOpResult {
            ok: out.ok,
            output: out.output,
        })
    }

    pub async fn git_push(&self, repo_path: &str) -> Result<GitOpResult> {
        let out = if gitcli::has_upstream(repo_path).await? {
            gitcli::run(repo_path, &["push"]).await?
        } else {
            let branch = gitcli::current_branch(repo_path)
                .await?
                .ok_or_else(|| AppError::new("detached_head", "Cannot push from a detached HEAD"))?;
            gitcli::run(repo_path, &["push", "-u", "origin", &branch]).await?
        };
        Ok(GitOpResult {
            ok: out.ok,
            output: out.output,
        })
    }

    /// The remote pull requests live on and its GitHub repository.
    async fn pr_remote(&self, repo_path: &str) -> Result<PrRemote> {
        let (name, url) = gitcli::pr_remote(repo_path).await?;
        let slug = remote::parse_remote_url(&url).ok_or_else(|| remote::not_github(&name))?;
        Ok(PrRemote { name, slug })
    }

    async fn pr_slug(&self, repo_path: &str) -> Result<RepoSlug> {
        Ok(self.pr_remote(repo_path).await?.slug)
    }

    async fn fetch_pr(&self, token: &str, slug: &RepoSlug, number: u64) -> Result<PrNode> {
        let data: RepositoryData<PullRequestField<PrNode>> = self
            .http
            .query(
                token,
                &get_pr_query(),
                json!({ "owner": slug.owner, "name": slug.name, "number": number }),
            )
            .await?;
        data.repository
            .and_then(|r| r.pull_request)
            .ok_or_else(|| AppError::not_found(format!("PR #{number} not found in {}", slug.full_name())))
    }

    async fn fetch_pr_files(&self, token: &str, slug: &RepoSlug, number: u64) -> Result<HashSet<String>> {
        let mut files = HashSet::new();
        let mut after: Option<String> = None;
        loop {
            let data: RepositoryData<PullRequestField<FilesField>> = self
                .http
                .query(
                    token,
                    FILES_QUERY,
                    json!({ "owner": slug.owner, "name": slug.name, "number": number, "after": after }),
                )
                .await?;
            let conn = data
                .repository
                .and_then(|r| r.pull_request)
                .ok_or_else(|| AppError::not_found(format!("PR #{number} not found")))?
                .files;
            let next = conn.next_cursor();
            files.extend(conn.into_items().into_iter().map(|f| f.path));
            match next {
                Some(cursor) => after = Some(cursor),
                None => return Ok(files),
            }
        }
    }

    async fn fetch_messages(&self, repo_path: &str, number: u64) -> Result<PrMessages> {
        let slug = self.pr_slug(repo_path).await?;
        let token = self.require_token().await?;
        let data: RepositoryData<PullRequestField<MessagesField>> = self
            .http
            .query(&token, MESSAGES_QUERY, json!({ "owner": slug.owner, "name": slug.name, "number": number }))
            .await?;
        data.repository
            .and_then(|r| r.pull_request)
            .map(pr_messages)
            .ok_or_else(|| AppError::not_found(format!("PR #{number} not found")))
    }

    async fn fetch_threads(&self, token: &str, slug: &RepoSlug, number: u64) -> Result<Vec<FullThread>> {
        let query = threads_query();
        let mut out = Vec::new();
        let mut after: Option<String> = None;
        loop {
            let data: RepositoryData<PullRequestField<ThreadsField>> = self
                .http
                .query(
                    token,
                    &query,
                    json!({ "owner": slug.owner, "name": slug.name, "number": number, "after": after }),
                )
                .await?;
            let conn = data
                .repository
                .and_then(|r| r.pull_request)
                .ok_or_else(|| AppError::not_found(format!("PR #{number} not found")))?
                .review_threads;
            let next = conn.next_cursor();
            for mut thread in conn.into_items() {
                let comments_conn = std::mem::replace(
                    &mut thread.comments,
                    Connection {
                        nodes: Vec::new(),
                        page_info: None,
                    },
                );
                let mut cursor = comments_conn.next_cursor();
                let mut comments = comments_conn.into_items();
                while let Some(c) = cursor {
                    let more = self.fetch_more_comments(token, &thread.id, &c).await?;
                    cursor = more.next_cursor();
                    comments.extend(more.into_items());
                }
                out.push(FullThread { thread, comments });
            }
            match next {
                Some(cursor) => after = Some(cursor),
                None => return Ok(out),
            }
        }
    }

    async fn fetch_more_comments(&self, token: &str, thread_id: &str, after: &str) -> Result<Connection<RemoteComment>> {
        let data: NodeData = self
            .http
            .query(token, &thread_comments_query(), json!({ "id": thread_id, "after": after }))
            .await?;
        data.node
            .and_then(|n| n.comments)
            .ok_or_else(|| AppError::not_found("review thread not found"))
    }

    pub async fn find_pr(&self, repo_path: &str) -> Result<Option<PullRequest>> {
        let PrRemote { name: remote_name, slug } = self.pr_remote(repo_path).await?;
        let token = self.require_token().await?;
        let Some(branch) = gitcli::current_branch(repo_path).await? else {
            return Ok(None);
        };
        // Fork PRs are checked out as a local `pr-<n>` branch (see `checkout_pr`), whose name doesn't
        // match the PR's head branch, so look the PR up by number. Only persist `pr.fork` when the
        // branch is explicitly configured for that PR, never from a bare `pr-<n>` branch name.
        let configured = configured_pr_number(repo_path, &branch).await;
        if let Some(number) = configured.or_else(|| branch_name_pr_number(&branch)) {
            if let Ok(pr) = self.fetch_pr(&token, &slug, number).await {
                if configured.is_some() {
                    self.remember_fork(repo_path, pr.number, &pr);
                }
                return Ok(Some(with_remote(pr.to_pull_request(), &remote_name)));
            }
        }
        let data: RepositoryData<PullRequestsField> = self
            .http
            .query(
                &token,
                &find_pr_query(),
                json!({ "owner": slug.owner, "name": slug.name, "branch": branch }),
            )
            .await?;
        let full = slug.full_name();
        let head_repo = branch_head_repo(repo_path, &branch).await.map(|s| s.full_name());
        let candidates: Vec<_> = data
            .repository
            .map(|r| r.pull_requests.into_items())
            .unwrap_or_default()
            .into_iter()
            .filter(|pr| {
                pr.head_ref_name == branch
                    && pr.head_repo_full_name().is_some_and(|name| {
                        name.eq_ignore_ascii_case(&full)
                            || head_repo.as_deref().is_some_and(|h| name.eq_ignore_ascii_case(h))
                    })
            })
            .collect();
        if let Some(open) = candidates.iter().find(|pr| pr.state == "OPEN") {
            return Ok(Some(with_remote(open.to_pull_request(), &remote_name)));
        }
        // A merged or closed PR still belongs to the branch until it gets commits the PR never had; a branch name
        // reused for new work must not show the old PR.
        let head = gitcli::head_sha(repo_path).await?;
        for pr in candidates {
            let unchanged = pr.head_ref_oid.eq_ignore_ascii_case(&head)
                || gitcli::is_ancestor(repo_path, &head, &pr.head_ref_oid).await.unwrap_or(false);
            if unchanged {
                return Ok(Some(with_remote(pr.to_pull_request(), &remote_name)));
            }
        }
        Ok(None)
    }

    /// Pushes `branch` from `repo_path` and opens a pull request into `base` on the PR remote. In a fork setup the
    /// branch goes to `origin` (your fork) and the PR is opened upstream as `owner:branch`.
    pub async fn create_pr(&self, repo_path: &str, branch: &str, base: &str, title: &str, body: &str, draft: bool) -> Result<CreatedPr> {
        let PrRemote { name: pr_remote_name, slug } = self.pr_remote(repo_path).await?;
        let token = self.require_token().await?;
        let remotes = gitcli::run_ok(repo_path, &["remote"]).await.unwrap_or_default();
        let push_remote = if remotes.lines().any(|r| r == "origin") { "origin".to_string() } else { pr_remote_name };
        let push_url = gitcli::run_ok(repo_path, &["remote", "get-url", &push_remote]).await?;
        let head_slug = remote::parse_remote_url(push_url.trim()).unwrap_or_else(|| slug.clone());
        push_branch(repo_path, &push_remote, branch).await?;
        let head = if head_slug.matches(&slug) { branch.to_string() } else { format!("{}:{branch}", head_slug.owner) };
        let repo: RepositoryData<RepositoryId> = self
            .http
            .query(&token, REPOSITORY_ID_QUERY, json!({ "owner": slug.owner, "name": slug.name }))
            .await?;
        let repository_id = repo.repository.ok_or_else(|| AppError::not_found(format!("{} not found on GitHub", slug.full_name())))?.id;
        let created: CreatePullRequestData = self
            .http
            .query(
                &token,
                CREATE_PR_MUTATION,
                json!({ "input": { "repositoryId": repository_id, "baseRefName": base, "headRefName": head, "title": title, "body": body, "draft": draft } }),
            )
            .await?;
        let pr = created
            .create_pull_request
            .and_then(|c| c.pull_request)
            .ok_or_else(|| AppError::internal("GitHub didn't return the new pull request"))?;
        Ok(CreatedPr { number: pr.number, url: pr.url })
    }

    /// Pushes a branch that already has a pull request (after its rounds were squashed again).
    async fn push_remote(&self, repo_path: &str) -> Result<String> {
        let remotes = gitcli::run_ok(repo_path, &["remote"]).await.unwrap_or_default();
        Ok(if remotes.lines().any(|r| r == "origin") { "origin".to_string() } else { self.pr_remote(repo_path).await?.name })
    }

    pub async fn push_task_branch(&self, repo_path: &str, branch: &str) -> Result<()> {
        let remote = self.push_remote(repo_path).await?;
        push_branch(repo_path, &remote, branch).await
    }

    /// Fetches `branch` from the push remote and returns the commit it's at there, or None when it isn't there.
    pub async fn remote_branch_tip(&self, repo_path: &str, branch: &str) -> Result<Option<String>> {
        let remote = self.push_remote(repo_path).await?;
        let tracking = format!("refs/remotes/{remote}/{branch}");
        let refspec = format!("+refs/heads/{branch}:{tracking}");
        let fetched = gitcli::run(repo_path, &["fetch", "--quiet", &remote, &refspec]).await?;
        if !fetched.ok {
            return Ok(None);
        }
        Ok(gitcli::run_ok(repo_path, &["rev-parse", "--verify", "--quiet", &tracking]).await.ok().map(|sha| sha.trim().to_string()))
    }

    /// `OPEN`, `MERGED` or `CLOSED`.
    pub async fn pr_state(&self, repo_path: &str, number: i64) -> Result<String> {
        let slug = self.pr_slug(repo_path).await?;
        let token = self.require_token().await?;
        let data: RepositoryData<PrStateField> = self
            .http
            .query(&token, PR_STATE_QUERY, json!({ "owner": slug.owner, "name": slug.name, "number": number }))
            .await?;
        data.repository
            .and_then(|r| r.pull_request)
            .map(|pr| pr.state)
            .ok_or_else(|| AppError::not_found(format!("pull request #{number} not found")))
    }

    pub async fn list_prs(&self, repo_path: &str) -> Result<Vec<PullRequest>> {
        let PrRemote { name: remote_name, slug } = self.pr_remote(repo_path).await?;
        let token = self.require_token().await?;
        let data: RepositoryData<PullRequestsField> = self
            .http
            .query(&token, &list_prs_query(), json!({ "owner": slug.owner, "name": slug.name }))
            .await?;
        Ok(data
            .repository
            .map(|r| r.pull_requests.into_items())
            .unwrap_or_default()
            .iter()
            .map(|pr| with_remote(pr.to_pull_request(), &remote_name))
            .collect())
    }

    pub async fn pr_inbox(&self) -> Result<PrInbox> {
        let token = self.require_token().await?;
        let data: InboxData = self
            .http
            .query(
                &token,
                &pr_inbox_query(),
                json!({ "direct": INBOX_DIRECT, "requested": INBOX_REQUESTED, "assigned": INBOX_ASSIGNED, "authored": INBOX_AUTHORED }),
            )
            .await?;
        let list = |conn: &Connection<InboxNode>| conn.nodes.iter().flatten().map(InboxNode::to_inbox_pr).collect();
        Ok(PrInbox {
            review_direct: list(&data.direct),
            review_requested: list(&data.requested),
            assigned: list(&data.assigned),
            authored: list(&data.authored),
        })
    }

    pub async fn view_pr(&self, repo_path: &str, url_or_number: String) -> Result<PullRequest> {
        let PrRemote { name: remote_name, slug } = self.pr_remote(repo_path).await?;
        let number = pr_number_from_input(&url_or_number, &slug, &remote_name)?;
        let token = self.require_token().await?;
        let pr = self.fetch_pr(&token, &slug, number).await?;
        fetch_base(repo_path, &remote_name, &pr.base_ref_name).await?;
        fetch_view_ref(repo_path, &remote_name, number).await?;
        self.remember_fork(repo_path, number, &pr);
        let pull = with_remote(pr.to_pull_request(), &remote_name);
        let meta = ViewedPr {
            number,
            title: pull.title.clone(),
            author: pull.author.clone(),
            url: pull.url.clone(),
            base_ref: pull.base_ref.clone(),
            base_remote: pull.base_remote.clone(),
            additions: pull.additions,
            deletions: pull.deletions,
            opened_at: crate::core::store::now(),
            state: pull.state.clone(),
            ended_at: None,
        };
        if let Ok(text) = serde_json::to_string(&meta) {
            let _ = self.store.set_setting(&pr_view_key(repo_path, number), &text);
        }
        Ok(pull)
    }

    fn remember_fork(&self, repo_path: &str, number: u64, pr: &PrNode) {
        let fork = if pr.is_cross_repository.unwrap_or(true) { "1" } else { "0" };
        let _ = self.store.set_setting(&pr_fork_key(repo_path, number), fork);
    }

    pub async fn viewed_prs(&self, repo_path: &str) -> Result<Vec<ViewedPr>> {
        let prefix = crate::core::review_copy::VIEW_REF_PREFIX;
        let out = gitcli::run_ok(repo_path, &["for-each-ref", "--format=%(refname)", prefix]).await?;
        let mut prs: Vec<ViewedPr> = out
            .lines()
            .filter_map(|line| line.trim().strip_prefix(prefix)?.parse::<u64>().ok())
            .map(|number| {
                let stored = self.store.get_setting(&pr_view_key(repo_path, number)).ok().flatten();
                stored
                    .and_then(|text| serde_json::from_str::<ViewedPr>(&text).ok())
                    .unwrap_or(ViewedPr { number, title: format!("Pull request #{number}"), author: String::new(), url: String::new(), base_ref: String::new(), base_remote: None, additions: 0, deletions: 0, opened_at: String::new(), state: String::new(), ended_at: None })
            })
            .collect();
        prs.sort_by(|a, b| b.opened_at.cmp(&a.opened_at));
        Ok(prs)
    }

    pub async fn refresh_viewed_states(&self, repo_path: &str) -> Result<Vec<ViewedPr>> {
        let prs = self.viewed_prs(repo_path).await?;
        let mut out = Vec::with_capacity(prs.len());
        for mut pr in prs {
            if pr.ended_at.is_none() {
                if let Ok(state) = self.pr_state(repo_path, pr.number as i64).await {
                    if state != "OPEN" {
                        pr.ended_at = Some(crate::core::store::now());
                    }
                    if state != pr.state {
                        pr.state = state;
                        if let Ok(text) = serde_json::to_string(&pr) {
                            let _ = self.store.set_setting(&pr_view_key(repo_path, pr.number), &text);
                        }
                    }
                }
            }
            out.push(pr);
        }
        Ok(out)
    }

    pub async fn forget_viewed_pr(&self, repo_path: &str, number: u64) -> Result<()> {
        let view = pr_view_ref(number);
        gitcli::run_ok(repo_path, &["update-ref", "-d", &view]).await?;
        self.store.delete_setting(&pr_view_key(repo_path, number))?;
        Ok(())
    }

    pub async fn adopt_viewed_pr(&self, repo_path: &str, number: u64) -> Result<()> {
        self.move_viewed_review(repo_path, repo_path, number).await.map(|_| ())
    }

    pub async fn move_viewed_review(&self, from_repo: &str, to_repo: &str, number: u64) -> Result<bool> {
        let moved = self.store.move_viewed_review_to(from_repo, to_repo, number, &pr_view_key(from_repo, number))?;
        if let Err(error) = gitcli::run_ok(from_repo, &["update-ref", "-d", &pr_view_ref(number)]).await {
            tracing::warn!("could not remove the view ref of PR #{number}: {}", error.message);
        }
        Ok(moved)
    }

    pub async fn pr_worktree_source(&self, repo_path: &str, number: u64) -> Result<crate::core::task::PrSource> {
        let PrRemote { name: remote_name, slug } = self.pr_remote(repo_path).await?;
        let token = self.require_token().await?;
        let pr = self.fetch_pr(&token, &slug, number).await?;
        fetch_base(repo_path, &remote_name, &pr.base_ref_name).await?;
        let branch = pr_branch(repo_path, &remote_name, &slug, &pr, number).await?;
        let same_repo = pr.head_repo_full_name().is_some_and(|name| name.eq_ignore_ascii_case(&slug.full_name()));
        let mut fetched = None;
        if let Some(head_remote) = &branch.head_remote {
            let tracking = format!("refs/remotes/{head_remote}/{}", branch.head);
            let refspec = format!("+refs/heads/{}:{tracking}", branch.head);
            if gitcli::run(repo_path, &["fetch", "--no-tags", head_remote, &refspec]).await?.ok {
                let sha = gitcli::run_ok(repo_path, &["rev-parse", &tracking]).await?;
                fetched = Some((branch.local.clone(), sha, Some(format!("{head_remote}/{}", branch.head))));
            }
        }
        let (local, head_sha, track) = match fetched {
            Some(found) => found,
            None => {
                let pr_head = format!("refs/diffity/pr-head/{number}");
                let refspec = format!("+refs/pull/{number}/head:{pr_head}");
                gitcli::run_ok(repo_path, &["fetch", "--no-tags", &remote_name, &refspec]).await?;
                (format!("pr-{number}"), gitcli::run_ok(repo_path, &["rev-parse", &pr_head]).await?, None)
            }
        };
        let head_repo = pr.head_repo_full_name().map(str::to_string);
        let cross_repo = pr.is_cross_repository.unwrap_or(!same_repo);
        let base_url = gitcli::run_ok(repo_path, &["remote", "get-url", &remote_name]).await.unwrap_or_default();
        let head_url = head_repo.as_ref().filter(|_| cross_repo).map(|name| {
            if !base_url.starts_with("http") {
                return format!("git@github.com:{name}.git");
            }
            match pr.head_repository.as_ref().and_then(|r| r.url.as_deref()) {
                Some(url) => format!("{}.git", url.trim_end_matches('/')),
                None => format!("https://github.com/{name}.git"),
            }
        });
        let login = self.auth_status().await.ok().and_then(|status| status.login);
        let owns_head = head_repo
            .as_deref()
            .and_then(|name| name.split('/').next())
            .zip(login.as_deref())
            .is_some_and(|(owner, login)| owner.eq_ignore_ascii_case(login));
        Ok(crate::core::task::PrSource {
            repo_path: repo_path.to_string(),
            number: number as i64,
            title: pr.title.clone(),
            url: pr.url.clone(),
            base_ref: format!("{remote_name}/{}", pr.base_ref_name),
            branch: local,
            head_ref: branch.head.clone(),
            head_remote: branch.head_remote.clone().or_else(|| same_repo.then(|| remote_name.clone())),
            head_repo,
            head_url,
            cross_repo,
            maintainer_can_modify: pr.maintainer_can_modify.unwrap_or(false) || owns_head,
            head_sha: head_sha.trim().to_string(),
            track,
        })
    }

    pub async fn get_pr(&self, repo_path: &str, number: u64) -> Result<PullRequest> {
        let PrRemote { name: remote_name, slug } = self.pr_remote(repo_path).await?;
        let token = self.require_token().await?;
        let pr = self.fetch_pr(&token, &slug, number).await?;
        Ok(with_remote(pr.to_pull_request(), &remote_name))
    }

    pub async fn checkout_pr(&self, repo_path: &str, url_or_number: String) -> Result<PullRequest> {
        let PrRemote { name: remote_name, slug } = self.pr_remote(repo_path).await?;
        let number = pr_number_from_input(&url_or_number, &slug, &remote_name)?;
        let token = self.require_token().await?;
        let pr = self.fetch_pr(&token, &slug, number).await?;
        self.remember_fork(repo_path, number, &pr);
        // The PR diff is `<remote>/<base>...HEAD`, so the base must be current too.
        fetch_base(repo_path, &remote_name, &pr.base_ref_name).await?;
        let branch = pr_branch(repo_path, &remote_name, &slug, &pr, number).await?;
        let worktrees = git::list_worktrees(Path::new(repo_path))?;
        if let Some(tree) = worktrees.iter().find(|tree| !tree.is_current && tree.branch.as_deref() == Some(branch.local.as_str())) {
            return Err(AppError::new("in_worktree", tree.path.clone()).with_detail(branch.local.clone()));
        }
        // Already on the PR's branch (e.g. its own worktree): keep local work, only fast-forward when that applies
        // cleanly. A copy that can't fast-forward (a rebased PR) is flagged in the PR view, see `update_pr_branch`.
        if worktrees.iter().any(|tree| tree.is_current && tree.branch.as_deref() == Some(branch.local.as_str())) {
            if let Some(sha) = fetch_pr_head(repo_path, &remote_name, number, &branch).await? {
                let _ = gitcli::run(repo_path, &["merge", "--ff-only", &sha]).await?;
            }
            return Ok(with_remote(pr.to_pull_request(), &remote_name));
        }
        gitcli::ensure_clean(repo_path, "checking out a PR").await?;
        // A merged PR's branch is often deleted: fall back to `pull/<n>/head`.
        let head = branch.head.as_str();
        let mut fetched_branch = None;
        if let Some(head_remote) = &branch.head_remote {
            let head_refspec = format!("+refs/heads/{head}:refs/remotes/{head_remote}/{head}");
            if gitcli::run(repo_path, &["fetch", head_remote, &head_refspec]).await?.ok {
                fetched_branch = Some(format!("{head_remote}/{head}"));
            }
        }
        if let Some(remote_ref) = fetched_branch {
            if gitcli::branch_exists(repo_path, head).await? {
                gitcli::run_ok(repo_path, &["checkout", head]).await?;
                let _ = gitcli::run(repo_path, &["merge", "--ff-only", &remote_ref]).await?;
            } else {
                gitcli::run_ok(repo_path, &["checkout", "-b", head, "--track", &remote_ref]).await?;
            }
        } else {
            let pull_ref = format!("pull/{number}/head");
            let branch = format!("pr-{number}");
            gitcli::run_ok(repo_path, &["fetch", &remote_name, &pull_ref]).await?;
            gitcli::run_ok(repo_path, &["checkout", "-B", &branch, "FETCH_HEAD"]).await?;
            let key = format!("branch.{branch}.{PR_BRANCH_CONFIG}");
            gitcli::run_ok(repo_path, &["config", &key, &number.to_string()]).await?;
        }
        Ok(with_remote(pr.to_pull_request(), &remote_name))
    }

    /// Brings the checked-out PR branch to the PR's latest head: a fast-forward, or with `reset` a hard reset when
    /// the PR was rebased (the old commits stay in the reflog). Fails with `ahead` when you have commits the PR lacks.
    pub async fn update_pr_branch(&self, repo_path: &str, number: u64, reset: bool) -> Result<()> {
        let PrRemote { name: remote_name, slug } = self.pr_remote(repo_path).await?;
        let token = self.require_token().await?;
        let pr = self.fetch_pr(&token, &slug, number).await?;
        let branch = pr_branch(repo_path, &remote_name, &slug, &pr, number).await?;
        if gitcli::current_branch(repo_path).await?.as_deref() != Some(branch.local.as_str()) {
            return Err(AppError::invalid(format!("PR #{number} is not the checked-out branch")));
        }
        gitcli::ensure_clean(repo_path, "updating the pull request").await?;
        let Some(sha) = fetch_pr_head(repo_path, &remote_name, number, &branch).await? else {
            return Err(AppError::new("git", format!("Could not fetch the latest commits of PR #{number}")));
        };
        if gitcli::is_ancestor(repo_path, "HEAD", &sha).await? {
            gitcli::run_ok(repo_path, &["merge", "--ff-only", &sha]).await?;
            return Ok(());
        }
        if gitcli::is_ancestor(repo_path, &sha, "HEAD").await? {
            return Err(AppError::new(
                "ahead",
                format!("Your branch has commits PR #{number} doesn't. Push them to update the pull request."),
            ));
        }
        if !reset {
            return Err(AppError::new(
                "diverged",
                format!("PR #{number} was rewritten (rebased or force-pushed), so your copy can't fast-forward."),
            ));
        }
        gitcli::run_ok(repo_path, &["reset", "--hard", &sha]).await?;
        Ok(())
    }

    pub async fn stash_push(&self, repo_path: &str, message: &str) -> Result<StashResult> {
        let sha = gitcli::stash_push(repo_path, message).await?;
        Ok(StashResult {
            sha,
            message: message.to_string(),
        })
    }

    pub async fn stash_restore(&self, repo_path: &str, sha: &str) -> Result<()> {
        gitcli::stash_restore(repo_path, sha).await
    }

    /// The PRs among `heads` whose local branch is checked out in another worktree, and where.
    pub async fn held_prs(&self, repo_path: &str, heads: Vec<PrHead>) -> Result<Vec<HeldPr>> {
        let PrRemote { name: remote_name, slug } = self.pr_remote(repo_path).await?;
        let trees: Vec<_> = git::list_worktrees(Path::new(repo_path))?.into_iter().filter(|tree| !tree.is_current).collect();
        let mut held = Vec::new();
        if trees.is_empty() {
            return Ok(held);
        }
        for head in heads {
            let branch = local_pr_branch(repo_path, &remote_name, &slug, head.head_repo.as_deref(), &head.head_ref, head.number).await?;
            if let Some(tree) = trees.iter().find(|tree| tree.branch.as_deref() == Some(branch.local.as_str())) {
                held.push(HeldPr { number: head.number, path: tree.path.clone(), branch: branch.local });
            }
        }
        Ok(held)
    }

    pub async fn checkout(&self, repo_path: &str, target: &str) -> Result<()> {
        gitcli::checkout(repo_path, target).await
    }

    /// Everything needed to decide which local comments can be posted to PR `pr_number`.
    async fn pr_context(&self, repo_path: &str, pr_number: u64) -> Result<PrContext> {
        let PrRemote { name: remote_name, slug } = self.pr_remote(repo_path).await?;
        let token = self.require_token().await?;
        let pr = self.fetch_pr(&token, &slug, pr_number).await?;
        let files = self.fetch_pr_files(&token, &slug, pr_number).await?;
        let shown = pr_shown(repo_path, &remote_name, &pr, pr_number).await?;
        let viewing = !shown.checked_out;
        let (pr_ref, head, locally_changed) = (shown.pr_ref, shown.head, shown.locally_changed);
        let store = self.store.clone();
        let repo = repo_path.to_string();
        let head_for_anchor = head.clone();
        let (threads, sessions, anchors, lines) = tokio::task::spawn_blocking(move || -> Result<_> {
            let repo_dir = std::path::Path::new(&repo);
            let pr_base = crate::core::diff::resolve_ref(repo_dir, &pr_ref)
                .ok()
                .and_then(|r| r.base_sha);
            let mut anchors = HashMap::new();
            let mut sessions = HashMap::new();
            for (session_id, session_ref) in db::list_repo_sessions(&store, &repo)? {
                let anchor = session_anchor(repo_dir, &session_ref, &pr_ref, &head_for_anchor, pr_base.as_deref());
                anchors.insert(session_id.clone(), anchor);
                sessions.insert(session_id, session_ref);
            }
            let threads = db::list_repo_threads(&store, &repo)?;
            add_view_anchors(&mut anchors, &sessions, &threads, |view| {
                session_anchor(repo_dir, view, &pr_ref, &head_for_anchor, pr_base.as_deref())
            });
            let mut lines = HashMap::new();
            let commented: HashSet<&str> = threads
                .iter()
                .filter(|t| t.github_thread_id.is_none() && t.file_path != crate::core::types::GENERAL_FILE_PATH)
                .map(|t| t.file_path.as_str())
                .collect();
            for path in commented {
                if let Ok(patch) = crate::core::diff::get_file_patch(repo_dir, &pr_ref, path, None, false, crate::core::diff::DEFAULT_CONTEXT_LINES) {
                    if let Some(file) = crate::core::repo_threads::index_patch(&patch).remove(path) {
                        lines.insert(path.to_string(), file);
                    }
                }
            }
            Ok((threads, sessions, anchors, lines))
        })
        .await
        .map_err(|e| AppError::internal(e.to_string()))??;
        let head_mismatch = (!head.eq_ignore_ascii_case(&pr.head_ref_oid)).then(|| {
            if viewing {
                return format!(
                    "PR #{pr_number} has new commits since you opened it (you're viewing {}, its head is {}). Click Update above the diff, check your comments still fit, then try again.",
                    short(&head),
                    short(&pr.head_ref_oid)
                );
            }
            format!(
                "Your local branch is at {} but PR #{pr_number}'s head is {}. Update it from the notice above the diff (or push your commits), then try again.",
                short(&head),
                short(&pr.head_ref_oid)
            )
        });
        Ok(PrContext {
            slug,
            token,
            pr,
            head_mismatch,
            anchors,
            sessions,
            threads,
            diff: review::PrDiff { files, lines, locally_changed },
        })
    }

    async fn fetch_pending_review(&self, token: &str, slug: &RepoSlug, number: u64) -> Result<Option<GithubPendingReview>> {
        let data: RepositoryData<PullRequestField<PendingReviewsField>> = self
            .http
            .query(
                token,
                PENDING_REVIEWS_QUERY,
                json!({ "owner": slug.owner, "name": slug.name, "number": number }),
            )
            .await?;
        let reviews = data
            .repository
            .and_then(|r| r.pull_request)
            .map(|p| p.reviews.into_items())
            .unwrap_or_default();
        Ok(reviews.into_iter().find(|r| r.viewer_did_author).map(|r| GithubPendingReview {
            id: r.id,
            comment_count: r.comments.total_count,
            url: r.url,
        }))
    }

    /// Your open comments not yet on GitHub (drafts and local threads from every view of the repo), each marked
    /// postable or with the reason it can't be posted to the PR.
    pub async fn review_candidates(&self, repo_path: &str, pr_number: u64) -> Result<ReviewCandidates> {
        let ctx = self.pr_context(repo_path, pr_number).await?;
        let github_pending = match self.fetch_pending_review(&ctx.token, &ctx.slug, pr_number).await {
            Ok(pending) => pending,
            Err(e) => {
                tracing::warn!("github: pending review lookup failed: {}", e.message);
                None
            }
        };
        let mut candidates = review::review_candidates(ctx.threads, &ctx.sessions, &ctx.anchors, &ctx.diff);
        if let Some(blocker) = &ctx.head_mismatch {
            for c in candidates.iter_mut().filter(|c| c.blocked_reason.is_none()) {
                c.blocked_reason = Some(format!("Can't be posted: {blocker}"));
            }
        }
        Ok(ReviewCandidates {
            candidates,
            blocker: ctx.head_mismatch,
            github_pending,
            pr_url: ctx.pr.url,
        })
    }

    /// Runs a GitHub mutation, or in dry-run mode records it in `result` and returns `None`.
    async fn mutate<T: serde::de::DeserializeOwned>(
        &self,
        token: &str,
        name: &str,
        query: &str,
        variables: serde_json::Value,
        result: &mut PushResult,
    ) -> Result<Option<T>> {
        if dry_run() {
            tracing::info!(target: "github_dry_run", "{name}: {}", serde_json::to_string_pretty(&variables).unwrap_or_default());
            result.dry_run = true;
            result.dry_run_mutations.push(json!({ "mutation": name, "variables": variables }));
            return Ok(None);
        }
        self.http.query(token, query, variables).await.map(Some)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn push_review(
        &self,
        repo_path: &str,
        session_id: &str,
        pr_number: u64,
        event: ReviewEvent,
        body: Option<String>,
        thread_ids: Option<Vec<String>>,
        review_id: Option<String>,
        pending_action: Option<GithubPendingAction>,
    ) -> Result<PushResult> {
        let _sync = self.thread_sync(repo_path).await?;
        let ctx = self.pr_context(repo_path, pr_number).await?;
        if let Some(message) = &ctx.head_mismatch {
            return Err(AppError::new("head_mismatch", message.clone()));
        }
        let token = ctx.token.as_str();

        let mut review_replies: Vec<(String, String, String)> = Vec::new();
        if let Some(rid) = &review_id {
            let review = self.store.get_review(rid)?;
            if review.state != ReviewState::Submitted {
                return Err(AppError::invalid("submit the review before pushing it to GitHub"));
            }
            review_replies = review::select_review(ctx.threads.clone(), rid).replies;
        }
        // Explicit thread ids may come from any of the repo's sessions (see `review_candidates`).
        let threads: Vec<Thread> = match (&thread_ids, &review_id) {
            (Some(ids), _) => {
                let wanted: HashSet<&str> = ids.iter().map(String::as_str).collect();
                ctx.threads
                    .iter()
                    .filter(|t| wanted.contains(t.id.as_str()) && t.github_thread_id.is_none() && !t.pending)
                    .cloned()
                    .collect()
            }
            (None, Some(rid)) => review::select_review(ctx.threads.clone(), rid).threads,
            (None, None) => ctx
                .threads
                .iter()
                .filter(|t| t.session_id == session_id)
                .filter(|t| t.status == ThreadStatus::Open && t.github_thread_id.is_none() && !t.pending)
                .cloned()
                .collect(),
        };

        let mut result = PushResult::default();
        let mut postable: Vec<&Thread> = Vec::new();
        for thread in &threads {
            match review::postable_reason(thread, review::thread_anchor(&ctx.anchors, thread), &ctx.diff) {
                None => postable.push(thread),
                Some(reason) => {
                    result.skipped += 1;
                    result.errors.push(format!("{} — {reason}", location(thread)));
                }
            }
        }
        let by_id: HashMap<&str, &Thread> = postable.iter().map(|t| (t.id.as_str(), *t)).collect();
        let candidates: Vec<PushCandidate> = postable.iter().map(|t| candidate_from_thread(t)).collect();
        let plan = review::build_review_plan(&candidates, &ctx.diff.files);
        result.skipped += plan.skipped.len() as u32;
        result.errors.extend(plan.skipped.iter().cloned());

        let review_body = review::compose_review_body(body.as_deref(), &plan.body_sections);
        let nothing_new = plan.drafts.is_empty() && review_body.is_empty() && event == ReviewEvent::Comment;
        if nothing_new && review_replies.is_empty() {
            if result.skipped > 0 {
                return Err(AppError::invalid(format!(
                    "Nothing was posted. {}",
                    result.errors.join("; ")
                )));
            }
            return Ok(result);
        }

        let pending = self.fetch_pending_review(token, &ctx.slug, pr_number).await?;
        let draft_values: Vec<&review::DraftThread> = plan.drafts.iter().map(|(_, d)| d).collect();
        let mut mapped: Vec<(String, String, Option<i64>)> = Vec::new();
        let github_review_id: Option<String> = match (pending, pending_action) {
            (Some(existing), None) => {
                return Err(pending_exists_error(pr_number, existing.comment_count));
            }
            (Some(existing), Some(GithubPendingAction::AddToExisting)) => {
                for (thread_id, draft) in &plan.drafts {
                    let mut input = serde_json::to_value(draft).unwrap_or_default();
                    input["pullRequestReviewId"] = json!(existing.id);
                    let added: Option<AddThreadData> = self
                        .mutate(token, "addPullRequestReviewThread", ADD_THREAD_MUTATION, json!({ "input": input }), &mut result)
                        .await
                        .map_err(|e| github_rejected(&e))?;
                    if let Some(thread) = added.and_then(|d| d.add_pull_request_review_thread.thread) {
                        let first = thread.comments.into_items().into_iter().next().and_then(|c| c.database_id);
                        mapped.push((thread_id.clone(), thread.id, first));
                    }
                }
                let submitted: Option<SubmitReviewData> = self
                    .mutate(
                        token,
                        "submitPullRequestReview",
                        SUBMIT_REVIEW_MUTATION,
                        json!({ "input": { "pullRequestReviewId": existing.id, "event": event_name(event), "body": review_body } }),
                        &mut result,
                    )
                    .await
                    .map_err(|e| github_rejected(&e))?;
                let node = submitted.and_then(|d| d.submit_pull_request_review.pull_request_review);
                result.review_url = node.as_ref().and_then(|n| n.url.clone()).or(existing.url);
                node.map(|n| n.id)
            }
            (existing, _) => {
                if let Some(existing) = existing {
                    let _: Option<serde_json::Value> = self
                        .mutate(
                            token,
                            "deletePullRequestReview",
                            DELETE_REVIEW_MUTATION,
                            json!({ "input": { "pullRequestReviewId": existing.id } }),
                            &mut result,
                        )
                        .await
                        .map_err(|e| github_rejected(&e))?;
                }
                if nothing_new {
                    None
                } else {
                    let input = json!({
                        "pullRequestId": ctx.pr.id,
                        "commitOID": ctx.pr.head_ref_oid,
                        "event": event_name(event),
                        "body": review_body,
                        "threads": draft_values,
                    });
                    let created: Option<AddReviewData> = self
                        .mutate(token, "addPullRequestReview", ADD_REVIEW_MUTATION, json!({ "input": input }), &mut result)
                        .await
                        .map_err(|e| {
                            if is_pending_conflict(&e.message) {
                                return pending_exists_error(pr_number, 0);
                            }
                            github_rejected(&e)
                        })?;
                    let node = created.and_then(|d| d.add_pull_request_review.pull_request_review);
                    if node.is_none() && !result.dry_run {
                        return Err(AppError::new("github", "GitHub did not return a review"));
                    }
                    result.review_url = node.as_ref().and_then(|n| n.url.clone());
                    node.map(|n| n.id)
                }
            }
        };

        for (github_thread_id, comment_id, reply_body) in &review_replies {
            let variables = json!({ "input": { "pullRequestReviewThreadId": github_thread_id, "body": reply_body } });
            match self.mutate::<ReplyData>(token, "addPullRequestReviewThreadReply", REPLY_MUTATION, variables, &mut result).await {
                Ok(Some(data)) => {
                    if let Some(id) = data.add_pull_request_review_thread_reply.comment.and_then(|c| c.database_id) {
                        db::set_comment_github_id(&self.store, comment_id, id)?;
                    }
                    result.pushed += 1;
                }
                Ok(None) => result.pushed += 1,
                Err(e) => {
                    result.failed += 1;
                    result.errors.push(format!("reply not synced: {}", e.message));
                }
            }
        }

        result.pushed += (plan.in_body.len() + plan.drafts.len()) as u32;
        if result.dry_run {
            return Ok(result);
        }
        result.posted_thread_ids.extend(plan.in_body.iter().cloned());

        if mapped.is_empty() && !plan.drafts.is_empty() {
            let review_id = github_review_id.unwrap_or_default();
            let remote_threads = self.fetch_threads(token, &ctx.slug, pr_number).await?;
            let mut remote: Vec<&FullThread> = remote_threads
                .iter()
                .filter(|ft| {
                    ft.comments
                        .first()
                        .and_then(|c| c.pull_request_review.as_ref())
                        .is_some_and(|r| r.id == review_id)
                })
                .collect();
            for (thread_id, draft) in &plan.drafts {
                let position = remote.iter().position(|ft| {
                    ft.thread.path == draft.path && ft.comments.first().is_some_and(|c| c.body.trim() == draft.body.trim())
                });
                let Some(position) = position else {
                    result
                        .errors
                        .push(format!("{}:{} — review created but thread could not be mapped", draft.path, draft.line));
                    continue;
                };
                let ft = remote.remove(position);
                mapped.push((thread_id.clone(), ft.thread.id.clone(), ft.comments.first().and_then(|c| c.database_id)));
            }
        }

        for (thread_id, github_thread_id, first_id) in &mapped {
            let Some(local) = by_id.get(thread_id.as_str()) else {
                continue;
            };
            db::set_thread_github_ids(&self.store, thread_id, github_thread_id, *first_id)?;
            result.posted_thread_ids.push(thread_id.clone());
            if let (Some(first_local), Some(id)) = (local.comments.first(), first_id) {
                db::set_comment_github_id(&self.store, &first_local.id, *id)?;
            }
            for extra in review::replies_to_post(local) {
                match self.post_reply(token, github_thread_id, &extra.body).await {
                    Ok(Some(id)) => db::set_comment_github_id(&self.store, &extra.id, id)?,
                    Ok(None) => {}
                    Err(e) => result.errors.push(format!("{} — reply not synced: {}", location(local), e.message)),
                }
            }
        }
        Ok(result)
    }

    async fn post_reply(&self, token: &str, github_thread_id: &str, body: &str) -> Result<Option<i64>> {
        let data: ReplyData = self
            .http
            .query(
                token,
                REPLY_MUTATION,
                json!({ "input": { "pullRequestReviewThreadId": github_thread_id, "body": body } }),
            )
            .await?;
        Ok(data.add_pull_request_review_thread_reply.comment.and_then(|c| c.database_id))
    }

    /// Open, unsynced threads from all of the repo's review sessions that can be pushed to the PR:
    /// the file is in the PR and the commented side is anchored like GitHub's PR diff.
    pub async fn pushable_threads(&self, repo_path: &str, pr_number: u64) -> Result<Vec<Thread>> {
        let PrRemote { name: remote_name, slug } = self.pr_remote(repo_path).await?;
        let token = self.require_token().await?;
        let pr = self.fetch_pr(&token, &slug, pr_number).await?;
        let pr_files = self.fetch_pr_files(&token, &slug, pr_number).await?;
        let shown = pr_shown(repo_path, &remote_name, &pr, pr_number).await?;
        let (pr_ref, head) = (shown.pr_ref, shown.head);
        let store = self.store.clone();
        let repo = repo_path.to_string();
        let (threads, anchors) = tokio::task::spawn_blocking(move || -> Result<_> {
            let repo_dir = std::path::Path::new(&repo);
            let pr_base = crate::core::diff::resolve_ref(repo_dir, &pr_ref)
                .ok()
                .and_then(|r| r.base_sha);
            let mut anchors = HashMap::new();
            let mut sessions = HashMap::new();
            for (session_id, session_ref) in db::list_repo_sessions(&store, &repo)? {
                let anchor = session_anchor(repo_dir, &session_ref, &pr_ref, &head, pr_base.as_deref());
                anchors.insert(session_id.clone(), anchor);
                sessions.insert(session_id, session_ref);
            }
            let threads = db::list_repo_threads(&store, &repo)?;
            add_view_anchors(&mut anchors, &sessions, &threads, |view| {
                session_anchor(repo_dir, view, &pr_ref, &head, pr_base.as_deref())
            });
            Ok((threads, anchors))
        })
        .await
        .map_err(|e| AppError::internal(e.to_string()))??;
        Ok(review::select_pushable(threads, &anchors, &pr_files))
    }

    fn recent_refresh(&self, key: &(String, String)) -> Result<Option<PrRefresh>> {
        Ok(lock(&self.refreshes)?
            .get(key)
            .filter(|(at, _)| at.elapsed() < REFRESH_INTERVAL)
            .map(|(at, refresh)| PrRefresh { refreshed_seconds_ago: at.elapsed().as_secs(), ..refresh.clone() }))
    }

    pub async fn refresh_pr(&self, repo_path: &str, view: &str) -> Result<PrRefresh> {
        let _one = self.refreshing.lock().await;
        let viewed = crate::core::review_copy::viewed_pr_number(view);
        let open = self.viewed_prs(repo_path).await?;
        let source = match viewed {
            Some(number) if open.iter().any(|pr| pr.number == number) => view.to_string(),
            Some(number) => {
                return Err(AppError::invalid(format!("pull request #{number} isn't open in Diffity. Ask the user to open it there first.")));
            }
            None => format!("branch {}", gitcli::current_branch(repo_path).await?.unwrap_or_default()),
        };
        let key = (repo_path.to_string(), source);
        if let Some(mut recent) = self.recent_refresh(&key)? {
            let head = viewed.map(pr_view_ref).unwrap_or_else(|| "HEAD".to_string());
            recent.has_new_commits = !gitcli::is_ancestor(repo_path, &recent.head_sha, &head).await?;
            return Ok(recent);
        }
        let pr = match viewed {
            Some(number) => self.get_pr(repo_path, number).await?,
            None => self.find_pr(repo_path).await?.ok_or_else(|| AppError::invalid(no_pr_message(&open)))?,
        };
        let number = pr.number;
        let (view, head) = match viewed {
            Some(_) => (view.to_string(), pr_view_ref(number)),
            None => (format!("{}/{}...HEAD", pr.base_remote.as_deref().unwrap_or("origin"), pr.base_ref), "HEAD".to_string()),
        };
        let messages = self.fetch_messages(repo_path, number).await?;
        let session = self.store.get_or_create_session(repo_path, &view)?;
        let pulled = self.pull_review(repo_path, &session.id, number).await?;
        let refresh = PrRefresh {
            number,
            title: pr.title,
            state: pr.state,
            view,
            new_threads: pulled.pulled,
            updated_threads: pulled.updated,
            has_new_commits: !gitcli::is_ancestor(repo_path, &pr.head_sha, &head).await?,
            head_sha: pr.head_sha,
            refreshed_seconds_ago: 0,
            messages,
        };
        lock(&self.refreshes)?.insert(key, (Instant::now(), refresh.clone()));
        Ok(refresh)
    }

    pub async fn pull_review(&self, repo_path: &str, session_id: &str, pr_number: u64) -> Result<PullResult> {
        let _sync = self.thread_sync(repo_path).await?;
        let slug = self.pr_slug(repo_path).await?;
        let token = self.require_token().await?;
        let remote_threads = self.fetch_threads(&token, &slug, pr_number).await?;
        // Threads already linked to GitHub may live in any session of the repo (e.g. pushed from `work`);
        // update them in place and only create new remote threads in `session_id`.
        let local: HashMap<String, Thread> = db::list_repo_threads(&self.store, repo_path)?
            .into_iter()
            .filter_map(|t| t.github_thread_id.clone().map(|id| (id, t)))
            .collect();
        let deleted = db::deleted_github_threads(&self.store)?;
        let mut result = PullResult::default();

        for full in &remote_threads {
            if deleted.contains(&full.thread.id) {
                result.skipped += 1;
                continue;
            }
            if let Some(existing) = local.get(&full.thread.id) {
                if self.merge_into_existing(existing, full)? {
                    result.updated += 1;
                } else {
                    result.skipped += 1;
                }
                continue;
            }
            let Some(spec) = review::map_remote_thread(&full.thread) else {
                result.skipped += 1;
                continue;
            };
            if full.comments.is_empty() {
                result.skipped += 1;
                continue;
            }
            let created_at = full.comments[0].created_at.as_str();
            let thread_id = db::insert_remote_thread(
                &self.store,
                &NewRemoteThread {
                    session_id,
                    file_path: &spec.file_path,
                    side: spec.side,
                    start_line: spec.start_line,
                    end_line: spec.end_line,
                    status: spec.status,
                    github_thread_id: &full.thread.id,
                    first_comment_id: full.comments[0].database_id,
                    created_at,
                },
            )?;
            for comment in &full.comments {
                insert_remote_comment(&self.store, &thread_id, comment)?;
            }
            result.pulled += 1;
        }
        Ok(result)
    }

    fn merge_into_existing(&self, existing: &Thread, full: &FullThread) -> Result<bool> {
        let mut changed = false;
        let known: HashSet<i64> = existing.comments.iter().filter_map(|c| c.github_comment_id).collect();
        let mut unlinked: Vec<&crate::core::types::Comment> = existing
            .comments
            .iter()
            .filter(|c| c.github_comment_id.is_none())
            .collect();
        for comment in &full.comments {
            let Some(id) = comment.database_id else {
                continue;
            };
            if known.contains(&id) {
                continue;
            }
            if let Some(pos) = unlinked.iter().position(|c| c.body.trim() == comment.body.trim()) {
                let local = unlinked.remove(pos);
                db::set_comment_github_id(&self.store, &local.id, id)?;
                continue;
            }
            insert_remote_comment(&self.store, &existing.id, comment)?;
            changed = true;
        }
        match (full.thread.is_resolved, existing.status) {
            (true, ThreadStatus::Open) => {
                db::set_thread_status(&self.store, &existing.id, ThreadStatus::Resolved)?;
                changed = true;
            }
            (false, ThreadStatus::Resolved) => {
                db::set_thread_status(&self.store, &existing.id, ThreadStatus::Open)?;
                changed = true;
            }
            _ => {}
        }
        Ok(changed)
    }

    pub async fn reply(&self, thread_id: &str, body: String) -> Result<Thread> {
        let thread = db::get_thread(&self.store, thread_id)?;
        let author = lock(&self.login)?.clone().unwrap_or_else(|| "you".to_string());
        let mut github_comment_id = None;
        if let Some(github_thread_id) = &thread.github_thread_id {
            let token = self.require_token().await?;
            github_comment_id = self.post_reply(&token, github_thread_id, &body).await?;
        }
        db::insert_comment(
            &self.store,
            thread_id,
            &NewComment {
                author_type: AuthorType::User,
                author_name: &author,
                body: &body,
                github_comment_id,
                created_at: None,
            },
        )?;
        if thread.github_thread_id.is_none() && thread.status != ThreadStatus::Open {
            db::reopen_thread(&self.store, thread_id)?;
        }
        db::get_thread(&self.store, thread_id)
    }

    /// Posts an existing local comment (e.g. Claude's reply) to its GitHub review thread as a reply.
    pub async fn post_comment_to_github(&self, comment_id: &str) -> Result<Thread> {
        let comment = self.store.get_comment(comment_id)?;
        if comment.github_comment_id.is_some() {
            return db::get_thread(&self.store, &comment.thread_id);
        }
        let thread = db::get_thread(&self.store, &comment.thread_id)?;
        let Some(github_thread_id) = thread.github_thread_id.clone() else {
            return Err(AppError::invalid("this thread is not on GitHub"));
        };
        let token = self.require_token().await?;
        let body = if comment.author_type == AuthorType::Agent {
            format!("{}\n\n<sub>Reply drafted by {} in Diffity.</sub>", comment.body.trim_end(), comment.author_name)
        } else {
            comment.body.clone()
        };
        if let Some(id) = self.post_reply(&token, &github_thread_id, &body).await? {
            db::set_comment_github_id(&self.store, comment_id, id)?;
        }
        db::get_thread(&self.store, &comment.thread_id)
    }

    /// Stages everything and commits it (no amend, no hooks bypass).
    pub async fn git_commit_all(&self, repo_path: &str, message: &str) -> Result<GitOpResult> {
        let message = message.trim();
        if message.is_empty() {
            return Err(AppError::invalid("a commit message is required"));
        }
        let add = gitcli::run(repo_path, &["add", "-A"]).await?;
        if !add.ok {
            return Ok(GitOpResult { ok: false, output: add.output });
        }
        let out = gitcli::run(repo_path, &["commit", "-m", message]).await?;
        Ok(GitOpResult { ok: out.ok, output: out.output })
    }

    /// Whether the user starred Diffity, or `None` when not signed in to GitHub.
    pub async fn diffity_starred(&self) -> Result<Option<bool>> {
        let Some(token) = self.token().await? else {
            return Ok(None);
        };
        self.http.is_starred(&token, DIFFITY_REPO).await.map(Some)
    }

    /// Stars Diffity's repository with the user's GitHub sign-in.
    pub async fn star_diffity(&self) -> Result<()> {
        let token = self.require_token().await?;
        self.http.star(&token, DIFFITY_REPO).await
    }

    /// Commits only the picked files (no amend, no hooks bypass); other staged changes stay staged.
    pub async fn git_commit_paths(&self, repo_path: &str, message: &str, paths: &[String]) -> Result<GitOpResult> {
        let message = message.trim();
        if message.is_empty() {
            return Err(AppError::invalid("a commit message is required"));
        }
        let out = gitcli::commit_paths(repo_path, message, paths).await?;
        Ok(GitOpResult { ok: out.ok, output: out.output })
    }

    /// Resolves or reopens a review thread on GitHub only.
    pub async fn push_resolved(&self, github_thread_id: &str, resolved: bool) -> Result<()> {
        let token = self.require_token().await?;
        let mutation = if resolved { RESOLVE_MUTATION } else { UNRESOLVE_MUTATION };
        let _: serde_json::Value = self
            .http
            .query(&token, mutation, json!({ "id": github_thread_id }))
            .await?;
        Ok(())
    }

    pub async fn set_resolved(&self, thread_id: &str, resolved: bool) -> Result<Thread> {
        let thread = db::get_thread(&self.store, thread_id)?;
        if let Some(github_thread_id) = &thread.github_thread_id {
            self.push_resolved(github_thread_id, resolved).await?;
        }
        let status = if resolved { ThreadStatus::Resolved } else { ThreadStatus::Open };
        db::set_thread_status(&self.store, thread_id, status)?;
        db::get_thread(&self.store, thread_id)
    }
}

struct PrContext {
    slug: RepoSlug,
    token: String,
    pr: PrNode,
    head_mismatch: Option<String>,
    anchors: HashMap<String, review::SessionAnchor>,
    sessions: HashMap<String, String>,
    threads: Vec<Thread>,
    diff: review::PrDiff,
}

fn location(thread: &Thread) -> String {
    if thread.file_path == crate::core::types::GENERAL_FILE_PATH {
        return "General comment".into();
    }
    if thread.start_line == 0 || thread.start_line == thread.end_line {
        return format!("{}:{}", thread.file_path, thread.end_line);
    }
    format!("{}:{}-{}", thread.file_path, thread.start_line, thread.end_line)
}

fn is_pending_conflict(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    lower.contains("one pending review") || lower.contains("pending review per pull request")
}

fn pending_exists_error(pr_number: u64, comment_count: u32) -> AppError {
    let comments = match comment_count {
        0 => String::new(),
        1 => " (1 comment)".into(),
        n => format!(" ({n} comments)"),
    };
    AppError::new(
        "pending_review_exists",
        format!(
            "You already have a pending review on PR #{pr_number} on GitHub{comments}. Add these comments to it, or discard it and post a new review."
        ),
    )
}

fn github_rejected(e: &AppError) -> AppError {
    if e.code == "github" {
        return AppError::new("github", format!("GitHub rejected the review: {}", e.message));
    }
    e.clone()
}

fn short(sha: &str) -> &str {
    sha.get(..7).unwrap_or(sha)
}

fn event_name(event: ReviewEvent) -> &'static str {
    match event {
        ReviewEvent::Comment => "COMMENT",
        ReviewEvent::Approve => "APPROVE",
        ReviewEvent::RequestChanges => "REQUEST_CHANGES",
    }
}


/// The repository a branch tracks (`branch.<b>.remote`), e.g. a fork after `gh pr checkout`.
fn pr_messages(field: MessagesField) -> PrMessages {
    let login = |author: Option<Actor>| author.map(|a| a.login).unwrap_or_else(|| "ghost".into());
    let older_messages_left_out = field.reviews.page_info.has_previous_page || field.comments.page_info.has_previous_page;
    let reviews = field.reviews.nodes.into_iter().flatten().filter_map(|r| {
        let created_at = r.submitted_at?;
        if r.state == "PENDING" || (r.state == "COMMENTED" && r.body.trim().is_empty()) {
            return None;
        }
        Some(PrMessage { author: login(r.author), review: Some(r.state), body: shorten(&r.body), created_at, url: r.url })
    });
    let comments = field.comments.nodes.into_iter().flatten().map(|c| PrMessage {
        author: login(c.author),
        review: None,
        body: shorten(&c.body),
        created_at: c.created_at,
        url: c.url,
    });
    let mut messages: Vec<PrMessage> = reviews.chain(comments).collect();
    messages.sort_by(|a, b| a.created_at.cmp(&b.created_at));
    PrMessages { messages, older_messages_left_out }
}

fn shorten(body: &str) -> String {
    let body = body.trim();
    match body.char_indices().nth(MAX_MESSAGE_CHARS) {
        Some((end, _)) => format!("{}… (cut, the rest is at `url`)", &body[..end]),
        None => body.to_string(),
    }
}

fn no_pr_message(open: &[ViewedPr]) -> String {
    let views: Vec<String> = open
        .iter()
        .filter(|pr| !pr.base_ref.is_empty())
        .map(|pr| format!("{}/{}...{}", pr.base_remote.as_deref().unwrap_or("origin"), pr.base_ref, pr_view_ref(pr.number)))
        .collect();
    if views.is_empty() {
        return "no pull request is open here: this branch has none, and none is open in Diffity. Ask the user to open it there first.".into();
    }
    format!("this branch has no pull request. Pass `ref` with one that is open in Diffity: {}.", views.join(", "))
}

fn with_remote(mut pr: PullRequest, remote: &str) -> PullRequest {
    pr.base_remote = Some(remote.to_string());
    pr
}

/// Where a PR's commits come from and the local branch it is reviewed on.
struct PrBranch {
    /// Our remote for the PR's head repository when its real branch is checked out (so pushing works).
    head_remote: Option<String>,
    head: String,
    local: String,
}

/// The real branch when its repository is one of our remotes (the PR's own repo, or your fork in a fork setup)
/// and no local branch of that name tracks something else (your own `main`, another fork's `fix`); otherwise
/// `pr-<n>`, checked out from `pull/<n>/head`.
async fn pr_branch(repo_path: &str, remote_name: &str, slug: &RepoSlug, pr: &PrNode, number: u64) -> Result<PrBranch> {
    local_pr_branch(repo_path, remote_name, slug, pr.head_repo_full_name(), &pr.head_ref_name, number).await
}

async fn local_pr_branch(repo_path: &str, remote_name: &str, slug: &RepoSlug, head_repo: Option<&str>, head_ref: &str, number: u64) -> Result<PrBranch> {
    let full = slug.full_name();
    let same_repo = head_repo.is_some_and(|name| name.eq_ignore_ascii_case(&full));
    let remote = if same_repo {
        Some(remote_name.to_string())
    } else {
        match head_repo.and_then(|name| remote::parse_remote_url(&format!("https://github.com/{name}"))) {
            Some(head_slug) => gitcli::remote_for(repo_path, &head_slug).await?,
            None => None,
        }
    };
    let head = head_ref.to_string();
    let head_remote = match remote {
        Some(remote) => match gitcli::upstream_of(repo_path, &head).await? {
            Some((tracked, merge)) if tracked != remote || merge != format!("refs/heads/{head}") => None,
            _ => Some(remote),
        },
        None => None,
    };
    let local = if head_remote.is_some() { head.clone() } else { format!("pr-{number}") };
    Ok(PrBranch { head_remote, head, local })
}

/// Fetches the PR's latest head (its branch, else `pull/<n>/head`) and returns the commit, `None` when neither fetches.
async fn fetch_pr_head(repo_path: &str, remote_name: &str, number: u64, branch: &PrBranch) -> Result<Option<String>> {
    if let Some(head_remote) = &branch.head_remote {
        let tracking = format!("refs/remotes/{head_remote}/{}", branch.head);
        let refspec = format!("+refs/heads/{}:{tracking}", branch.head);
        if gitcli::run(repo_path, &["fetch", head_remote, &refspec]).await?.ok {
            return Ok(Some(gitcli::run_ok(repo_path, &["rev-parse", &tracking]).await?));
        }
    }
    let pull_ref = format!("pull/{number}/head");
    if !gitcli::run(repo_path, &["fetch", remote_name, &pull_ref]).await?.ok {
        return Ok(None);
    }
    Ok(Some(gitcli::run_ok(repo_path, &["rev-parse", "FETCH_HEAD"]).await?))
}

struct PrRemote {
    name: String,
    slug: RepoSlug,
}

pub fn pr_view_ref(number: u64) -> String {
    format!("{}{number}", crate::core::review_copy::VIEW_REF_PREFIX)
}

pub fn pr_fork_key(repo_path: &str, number: u64) -> String {
    format!("pr.fork:{repo_path}#{number}")
}

pub async fn untrusted_checkout(store: &Store, repo_path: &str) -> bool {
    if let Ok(Some(fork)) = crate::core::task::pr_fork_at(store, repo_path) {
        return fork;
    }
    let Ok(Some(branch)) = gitcli::current_branch(repo_path).await else {
        return false;
    };
    let Some(number) = linked_pr_number(repo_path, &branch).await else {
        return false;
    };
    match store.get_setting(&pr_fork_key(repo_path, number)).ok().flatten().as_deref() {
        Some(flag) => flag == "1",
        None => {
            let key = format!("branch.{branch}.remote");
            let remote = gitcli::run(repo_path, &["config", "--get", &key]).await.ok().filter(|out| out.ok).map(|out| out.output.trim().to_string());
            remote.as_deref() != Some("origin")
        }
    }
}

fn pr_view_key(repo_path: &str, number: u64) -> String {
    format!("pr.view:{repo_path}#{number}")
}

fn pr_number_from_input(input: &str, slug: &RepoSlug, remote_name: &str) -> Result<u64> {
    let input = input.trim();
    if let Some(pr_ref) = remote::parse_pr_url(input) {
        if !pr_ref.slug.matches(slug) {
            return Err(AppError::new(
                "wrong_repo",
                format!(
                    "PR belongs to {} but this repository's pull requests are on {} (the `{remote_name}` remote)",
                    pr_ref.slug.full_name(),
                    slug.full_name()
                ),
            ));
        }
        return Ok(pr_ref.number);
    }
    input
        .trim_start_matches('#')
        .parse::<u64>()
        .map_err(|_| AppError::invalid("expected a PR number or GitHub PR URL"))
}

async fn fetch_base(repo_path: &str, remote_name: &str, base: &str) -> Result<()> {
    let base_refspec = format!("+refs/heads/{base}:refs/remotes/{remote_name}/{base}");
    gitcli::run_ok(repo_path, &["fetch", remote_name, &base_refspec]).await?;
    Ok(())
}

async fn fetch_view_ref(repo_path: &str, remote_name: &str, number: u64) -> Result<()> {
    let refspec = format!("+refs/pull/{number}/head:{}", pr_view_ref(number));
    gitcli::run_ok(repo_path, &["fetch", "--no-tags", remote_name, &refspec]).await?;
    Ok(())
}

async fn is_checked_out(repo_path: &str, pr: &PrNode, number: u64) -> bool {
    let Ok(Some(branch)) = gitcli::current_branch(repo_path).await else {
        return false;
    };
    if linked_pr_number(repo_path, &branch).await == Some(number) {
        return true;
    }
    !pr.is_cross_repository.unwrap_or(false) && branch == pr.head_ref_name
}

struct PrShown {
    checked_out: bool,
    pr_ref: String,
    head: String,
    locally_changed: HashSet<String>,
}

async fn pr_shown(repo_path: &str, remote_name: &str, pr: &PrNode, number: u64) -> Result<PrShown> {
    if is_checked_out(repo_path, pr, number).await {
        return Ok(PrShown {
            checked_out: true,
            pr_ref: format!("{remote_name}/{}...HEAD", pr.base_ref_name),
            head: gitcli::head_sha(repo_path).await?,
            locally_changed: gitcli::changed_files(repo_path).await?,
        });
    }
    let view = pr_view_ref(number);
    let target = format!("{view}^{{commit}}");
    let existing = gitcli::run(repo_path, &["rev-parse", "--verify", "--quiet", &target]).await?;
    let head = if existing.ok && !existing.output.trim().is_empty() {
        existing.output.trim().to_string()
    } else {
        fetch_view_ref(repo_path, remote_name, number).await?;
        gitcli::run_ok(repo_path, &["rev-parse", "--verify", &target]).await?.trim().to_string()
    };
    Ok(PrShown {
        checked_out: false,
        pr_ref: format!("{remote_name}/{}...{view}", pr.base_ref_name),
        head,
        locally_changed: HashSet::new(),
    })
}

async fn branch_head_repo(repo_path: &str, branch: &str) -> Option<RepoSlug> {
    let key = format!("branch.{branch}.remote");
    let out = gitcli::run(repo_path, &["config", "--get", &key]).await.ok().filter(|out| out.ok)?;
    let remote = out.output.trim().to_string();
    if let Some(slug) = remote::parse_remote_url(&remote) {
        return Some(slug);
    }
    let url_key = format!("remote.{remote}.url");
    let url = gitcli::run(repo_path, &["config", "--get", &url_key]).await.ok().filter(|out| out.ok)?;
    remote::parse_remote_url(url.output.trim())
}

async fn configured_pr_number(repo_path: &str, branch: &str) -> Option<u64> {
    let merge_key = format!("branch.{branch}.merge");
    let merge = gitcli::run(repo_path, &["config", "--get", &merge_key])
        .await
        .ok()
        .filter(|out| out.ok)
        .map(|out| out.output.trim().to_string());
    if let Some(n) = merge
        .as_deref()
        .and_then(|m| m.strip_prefix("refs/pull/"))
        .and_then(|rest| rest.strip_suffix("/head"))
        .and_then(|n| n.parse::<u64>().ok())
    {
        return Some(n);
    }
    let key = format!("branch.{branch}.{PR_BRANCH_CONFIG}");
    gitcli::run(repo_path, &["config", "--get", &key])
        .await
        .ok()
        .filter(|out| out.ok)
        .and_then(|out| out.output.trim().parse::<u64>().ok())
}

fn branch_name_pr_number(branch: &str) -> Option<u64> {
    branch.strip_prefix("pr-").and_then(|n| n.parse::<u64>().ok())
}

async fn linked_pr_number(repo_path: &str, branch: &str) -> Option<u64> {
    match configured_pr_number(repo_path, branch).await {
        Some(n) => Some(n),
        None => branch_name_pr_number(branch),
    }
}

/// Anchors for threads left in another view of their session's review (`main` in the review of `main...HEAD`).
fn add_view_anchors(
    anchors: &mut HashMap<String, review::SessionAnchor>,
    sessions: &HashMap<String, String>,
    threads: &[Thread],
    anchor_of: impl Fn(&str) -> review::SessionAnchor,
) {
    for thread in threads {
        let Some(view) = thread.view_ref.as_deref() else {
            continue;
        };
        if sessions.get(&thread.session_id).map(String::as_str) == Some(view) {
            continue;
        }
        anchors
            .entry(review::view_anchor_key(&thread.session_id, view))
            .or_insert_with(|| anchor_of(view));
    }
}

fn session_anchor(
    repo: &std::path::Path,
    session_ref: &str,
    pr_ref: &str,
    head: &str,
    pr_base: Option<&str>,
) -> review::SessionAnchor {
    let is_pr_session = session_ref == pr_ref;
    if session_ref == crate::core::types::TREE_REF {
        return review::SessionAnchor {
            new_matches: true,
            new_is_local: true,
            ..Default::default()
        };
    }
    let Ok(resolved) = crate::core::diff::resolve_ref(repo, session_ref) else {
        return review::SessionAnchor {
            new_matches: is_pr_session,
            old_matches: is_pr_session,
            is_pr_session,
            new_is_local: false,
        };
    };
    let same = |a: Option<&str>, b: Option<&str>| matches!((a, b), (Some(a), Some(b)) if a.eq_ignore_ascii_case(b));
    review::SessionAnchor {
        new_matches: same(resolved.head_sha.as_deref(), Some(head)),
        old_matches: is_pr_session || same(resolved.base_sha.as_deref(), pr_base),
        is_pr_session,
        // `work`, `staged`, `unstaged` and bare refs compare against the working tree or index; ranges end at a commit.
        new_is_local: !session_ref.contains(".."),
    }
}

fn candidate_from_thread(thread: &Thread) -> PushCandidate {
    PushCandidate {
        thread_id: thread.id.clone(),
        file_path: thread.file_path.clone(),
        side: thread.side,
        start_line: thread.start_line,
        end_line: thread.end_line,
        severity: thread.severity,
        comments: thread
            .comments
            .iter()
            .map(|c| PushComment {
                author_name: c.author_name.clone(),
                body: c.body.clone(),
            })
            .collect(),
    }
}

fn insert_remote_comment(store: &Store, thread_id: &str, comment: &RemoteComment) -> Result<()> {
    let author_type = if review::is_bot(comment.author.as_ref()) {
        AuthorType::Agent
    } else {
        AuthorType::Github
    };
    let name = comment.author.as_ref().map(|a| a.login.as_str()).unwrap_or("ghost");
    db::insert_comment(
        store,
        thread_id,
        &NewComment {
            author_type,
            author_name: name,
            body: &comment.body,
            github_comment_id: comment.database_id,
            created_at: Some(&comment.created_at),
        },
    )?;
    Ok(())
}

async fn push_branch(repo_path: &str, remote: &str, branch: &str) -> Result<()> {
    let refspec = format!("{branch}:{branch}");
    // No force: a rejected push means the remote has commits this branch doesn't, and those must not be overwritten.
    let pushed = gitcli::run(repo_path, &["push", "-u", remote, &refspec]).await?;
    if !pushed.ok {
        return Err(AppError::git_failed(format!("could not push {branch}: {}", pushed.output.trim())));
    }
    Ok(())
}

#[cfg(test)]
mod thread_sync_tests {
    use super::*;
    use std::time::Duration;

    #[tokio::test]
    async fn one_thread_sync_runs_per_repo() {
        let github = GithubService::new(Arc::new(Store::open_in_memory().unwrap()));
        let held = github.thread_sync("/a").await.unwrap();
        assert!(tokio::time::timeout(Duration::from_millis(50), github.thread_sync("/a")).await.is_err());
        assert!(tokio::time::timeout(Duration::from_millis(50), github.thread_sync("/b")).await.is_ok());
        drop(held);
        assert!(tokio::time::timeout(Duration::from_millis(50), github.thread_sync("/a")).await.is_ok());
    }

    fn viewed(number: u64) -> ViewedPr {
        serde_json::from_value(json!({ "number": number, "title": "t", "author": "a", "url": "u", "baseRef": "main", "baseRemote": "upstream" })).unwrap()
    }

    #[test]
    fn messages_keep_verdicts_and_words_in_order() {
        let page = json!({ "hasPreviousPage": false });
        let field: MessagesField = serde_json::from_value(json!({
            "reviews": { "pageInfo": { "hasPreviousPage": true }, "nodes": [
                { "state": "APPROVED", "body": "", "submittedAt": "2026-01-03T00:00:00Z", "url": "a", "author": null },
                { "state": "COMMENTED", "body": " ", "submittedAt": "2026-01-01T00:00:00Z", "url": "b", "author": null },
                { "state": "PENDING", "body": "mine", "submittedAt": null, "url": "c", "author": null },
                { "state": "CHANGES_REQUESTED", "body": "split this", "submittedAt": "2026-01-01T00:00:00Z", "url": "d", "author": { "login": "ana", "__typename": "User" } }
            ] },
            "comments": { "pageInfo": page, "nodes": [
                { "body": "é".repeat(MAX_MESSAGE_CHARS + 1), "createdAt": "2026-01-02T00:00:00Z", "url": "e", "author": { "login": "bo", "__typename": "User" } }
            ] }
        }))
        .unwrap();
        let out = pr_messages(field);
        assert!(out.older_messages_left_out);
        assert_eq!(out.messages.iter().map(|m| m.url.as_str()).collect::<Vec<_>>(), ["d", "e", "a"]);
        assert_eq!((out.messages[0].author.as_str(), out.messages[0].body.as_str()), ("ana", "split this"));
        assert!(out.messages[1].review.is_none() && out.messages[1].body.contains("(cut"));
        assert_eq!((out.messages[2].author.as_str(), out.messages[2].review.as_deref()), ("ghost", Some("APPROVED")));
    }

    #[test]
    fn names_the_open_pull_requests_when_the_branch_has_none() {
        assert!(no_pr_message(&[]).contains("Ask the user to open it"));
        assert!(no_pr_message(&[viewed(12)]).contains("upstream/main...refs/diffity/pr/12"));
    }

    #[test]
    fn a_recent_refresh_is_reused_until_it_is_old() {
        let github = GithubService::new(Arc::new(Store::open_in_memory().unwrap()));
        let key = ("/a".to_string(), "branch main".to_string());
        let refresh = PrRefresh { number: 7, title: "t".into(), state: "OPEN".into(), view: "origin/main...HEAD".into(), new_threads: 1, updated_threads: 0, has_new_commits: false, head_sha: "abc".into(), refreshed_seconds_ago: 0, messages: PrMessages::default() };
        assert!(github.recent_refresh(&key).unwrap().is_none());
        let ago = |seconds| Instant::now().checked_sub(Duration::from_secs(seconds)).unwrap();
        lock(&github.refreshes).unwrap().insert(key.clone(), (ago(5), refresh.clone()));
        assert_eq!(github.recent_refresh(&key).unwrap().unwrap().refreshed_seconds_ago, 5);
        lock(&github.refreshes).unwrap().insert(key.clone(), (ago(31), refresh));
        assert!(github.recent_refresh(&key).unwrap().is_none());
    }

    async fn mock_graphql(expected_needle: &'static str, body: serde_json::Value) -> (String, tokio::task::JoinHandle<()>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let payload = body.to_string();
        let handle = tokio::spawn(async move {
            tokio::time::timeout(std::time::Duration::from_secs(5), async {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut raw = Vec::new();
                let mut buf = [0u8; 4096];
                let mut expected_total: Option<usize> = None;
                loop {
                    let n = socket.read(&mut buf).await.unwrap();
                    if n == 0 { break; }
                    raw.extend_from_slice(&buf[..n]);
                    if expected_total.is_none() {
                        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                            let headers = String::from_utf8_lossy(&raw[..pos]);
                            let content_len = headers
                                .lines()
                                .find_map(|line| {
                                    let (k, v) = line.split_once(':')?;
                                    k.eq_ignore_ascii_case("content-length").then(|| v.trim().parse::<usize>().ok())?
                                })
                                .unwrap_or(0);
                            expected_total = Some(pos + 4 + content_len);
                        }
                    }
                    if expected_total.is_some_and(|total| raw.len() >= total) { break; }
                }
                let req = String::from_utf8_lossy(&raw);
                assert!(req.contains(expected_needle), "unexpected GraphQL request: {req}");
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    payload.len(),
                    payload
                );
                socket.write_all(resp.as_bytes()).await.unwrap();
                let _ = socket.shutdown().await;
            })
            .await
            .expect("mock GraphQL server timed out");
        });
        (format!("http://{addr}"), handle)
    }

    fn init_git_repo(branch: &str, extra_config: &[(&str, &str)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let run = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .args(["-c", "core.hooksPath=/dev/null"])
                .args(args)
                .current_dir(dir.path())
                .output()
                .unwrap();
            assert!(out.status.success(), "git {args:?} failed: {}", String::from_utf8_lossy(&out.stderr));
        };
        run(&["init", "-b", branch]);
        run(&["config", "user.email", "test@example.com"]);
        run(&["config", "user.name", "Test"]);
        run(&["config", "commit.gpgsign", "false"]);
        run(&["remote", "add", "origin", "https://github.com/org/repo.git"]);
        std::fs::write(dir.path().join("README.md"), "hi\n").unwrap();
        run(&["add", "README.md"]);
        run(&["commit", "-m", "init"]);
        for (key, value) in extra_config {
            run(&["config", key, value]);
        }
        dir
    }

    fn pr_node_json(number: u64, head_ref: &str, is_cross_repo: Option<bool>) -> serde_json::Value {
        let mut node = json!({
            "id": format!("PR_{number}"), "number": number, "title": "Test PR",
            "url": format!("https://github.com/org/repo/pull/{number}"), "state": "OPEN", "isDraft": false,
            "author": { "login": "alice" }, "baseRefName": "main", "headRefName": head_ref, "headRefOid": "deadbeef",
            "reviewDecision": null, "body": "",
            "headRepository": { "nameWithOwner": "org/repo", "url": "https://github.com/org/repo" },
            "commits": { "nodes": [] }, "createdAt": "2026-01-01T00:00:00Z", "updatedAt": "2026-01-01T00:00:00Z",
            "additions": 1, "deletions": 0, "changedFiles": 1, "maintainerCanModify": true,
            "reviewThreads": { "totalCount": 0 }
        });
        if let Some(flag) = is_cross_repo {
            node["isCrossRepository"] = json!(flag);
        }
        node
    }

    fn service_with_url(store: Arc<Store>, url: String) -> GithubService {
        let mut svc = GithubService::new(store);
        svc.http = Http::with_graphql_url(url);
        *lock(&svc.token).unwrap() = Some("test-token".into());
        svc
    }

    #[tokio::test]
    async fn find_pr_configured_branch_persists_fork_status() {
        let configs = [
            ("feat", format!("branch.feat.{PR_BRANCH_CONFIG}"), "42"),
            ("feat", "branch.feat.merge".to_string(), "refs/pull/42/head"),
        ];
        for (branch, key, value) in &configs {
            for (is_cross, expected_flag, expected_untrusted) in [(Some(false), "0", false), (Some(true), "1", true), (None, "1", true)] {
                let repo = init_git_repo(branch, &[(key.as_str(), value)]);
                let repo_path = repo.path().to_str().unwrap();
                let store = Arc::new(Store::open_in_memory().unwrap());
                assert!(untrusted_checkout(&store, repo_path).await);

                let (url, server) = mock_graphql(
                    "pullRequest(number:",
                    json!({ "data": { "repository": { "pullRequest": pr_node_json(42, branch, is_cross) } } }),
                )
                .await;
                let pr = service_with_url(store.clone(), url).find_pr(repo_path).await.unwrap().unwrap();
                server.await.unwrap();
                assert_eq!(pr.number, 42);
                assert_eq!(store.get_setting(&pr_fork_key(repo_path, 42)).unwrap().as_deref(), Some(expected_flag));
                assert_eq!(untrusted_checkout(&store, repo_path).await, expected_untrusted);
            }
        }
    }

    #[tokio::test]
    async fn find_pr_name_heuristic_does_not_trust_unconfigured_branch() {
        let repo = init_git_repo("pr-7", &[]);
        let repo_path = repo.path().to_str().unwrap();
        let store = Arc::new(Store::open_in_memory().unwrap());
        let (url, server) = mock_graphql(
            "pullRequest(number:",
            json!({ "data": { "repository": { "pullRequest": pr_node_json(7, "feat", Some(false)) } } }),
        )
        .await;
        let pr = service_with_url(store.clone(), url).find_pr(repo_path).await.unwrap().unwrap();
        server.await.unwrap();
        assert_eq!(pr.number, 7);
        assert_eq!(store.get_setting(&pr_fork_key(repo_path, 7)).unwrap(), None);
        assert!(untrusted_checkout(&store, repo_path).await, "bare pr-<n> branch without remote or explicit link stays untrusted");
    }
}
