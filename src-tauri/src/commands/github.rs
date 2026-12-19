use crate::core::types::Thread;
use crate::core::AppError;
use crate::github::{
    DeviceCode, GitOpResult, GithubAuthStatus, GithubPendingAction, HeldPr, PrHead, PrInbox, PullRequest, PullResult, PushResult, ReviewCandidates,
    ReviewEvent, StashResult,
};
use serde_json::json;
use tauri::{AppHandle, Emitter, State};

use crate::state::AppState;

fn emit_threads_changed(app: &AppHandle, session_id: &str) {
    let _ = app.emit("threads-changed", json!({ "sessionId": session_id }));
}

#[tauri::command]
pub async fn github_auth_status(state: State<'_, AppState>) -> Result<GithubAuthStatus, AppError> {
    state.github.auth_status().await
}

/// The sign-in pull requests of `repo_path` use (glab's for a GitLab remote); without a repository, any that works.
#[tauri::command]
pub async fn forge_auth_status(state: State<'_, AppState>, repo_path: Option<String>) -> Result<GithubAuthStatus, AppError> {
    state.github.forge_auth_status(repo_path.as_deref()).await
}

/// The GitLab instances the `glab` CLI is set up for.
#[tauri::command]
pub async fn gitlab_hosts(state: State<'_, AppState>, refresh: Option<bool>) -> Result<Vec<crate::gitlab::glab::GlabHost>, AppError> {
    state.github.gitlab_hosts(refresh.unwrap_or(false)).await
}

#[tauri::command]
pub async fn github_import_gh_token(state: State<'_, AppState>) -> Result<GithubAuthStatus, AppError> {
    state.github.import_gh_token().await
}

#[tauri::command]
pub async fn github_set_token(state: State<'_, AppState>, token: String) -> Result<GithubAuthStatus, AppError> {
    state.github.set_token(token).await
}

#[tauri::command]
pub async fn github_device_start(state: State<'_, AppState>) -> Result<DeviceCode, AppError> {
    state.github.device_start().await
}

#[tauri::command]
pub async fn github_device_poll(state: State<'_, AppState>, device_code: String) -> Result<GithubAuthStatus, AppError> {
    state.github.device_poll(device_code).await
}

#[tauri::command]
pub async fn github_logout(state: State<'_, AppState>) -> Result<(), AppError> {
    state.github.logout().await
}

#[tauri::command]
pub async fn git_fetch(app: AppHandle, state: State<'_, AppState>, repo_path: String) -> Result<GitOpResult, AppError> {
    let result = state.github.git_fetch(&repo_path).await?;
    let _ = app.emit("repo-changed", json!({ "repoPath": repo_path }));
    Ok(result)
}

#[tauri::command]
pub async fn git_pull(app: AppHandle, state: State<'_, AppState>, repo_path: String) -> Result<GitOpResult, AppError> {
    let result = state.github.git_pull(&repo_path).await?;
    let _ = app.emit("repo-changed", json!({ "repoPath": repo_path }));
    Ok(result)
}

#[tauri::command]
pub async fn git_push(app: AppHandle, state: State<'_, AppState>, repo_path: String) -> Result<GitOpResult, AppError> {
    let result = state.github.git_push(&repo_path).await?;
    let _ = app.emit("repo-changed", json!({ "repoPath": repo_path }));
    Ok(result)
}

#[tauri::command]
pub async fn git_commit_all(app: AppHandle, state: State<'_, AppState>, repo_path: String, message: String) -> Result<GitOpResult, AppError> {
    let result = state.github.git_commit_all(&repo_path, &message).await?;
    let _ = app.emit("repo-changed", json!({ "repoPath": repo_path }));
    Ok(result)
}

#[tauri::command]
pub async fn git_commit_paths(
    app: AppHandle,
    state: State<'_, AppState>,
    repo_path: String,
    message: String,
    paths: Vec<String>,
) -> Result<GitOpResult, AppError> {
    let result = state.github.git_commit_paths(&repo_path, &message, &paths).await?;
    let _ = app.emit("repo-changed", json!({ "repoPath": repo_path }));
    Ok(result)
}

#[tauri::command]
pub async fn github_diffity_starred(state: State<'_, AppState>) -> Result<Option<bool>, AppError> {
    state.github.diffity_starred().await
}

#[tauri::command]
pub async fn github_star_diffity(state: State<'_, AppState>) -> Result<(), AppError> {
    state.github.star_diffity().await
}

#[tauri::command]
pub async fn github_post_comment(app: AppHandle, state: State<'_, AppState>, comment_id: String) -> Result<Thread, AppError> {
    let thread = state.github.post_comment_to_github(&comment_id).await?;
    emit_threads_changed(&app, &thread.session_id);
    Ok(thread)
}

#[tauri::command]
pub async fn find_pr(state: State<'_, AppState>, repo_path: String) -> Result<Option<PullRequest>, AppError> {
    state.github.find_pr(&repo_path).await
}

#[tauri::command]
pub async fn list_prs(state: State<'_, AppState>, repo_path: String) -> Result<Vec<PullRequest>, AppError> {
    state.github.list_prs(&repo_path).await
}

#[tauri::command]
pub async fn github_pr_inbox(state: State<'_, AppState>) -> Result<PrInbox, AppError> {
    state.github.pr_inbox().await
}

#[tauri::command]
pub async fn view_pr(state: State<'_, AppState>, repo_path: String, url_or_number: String) -> Result<PullRequest, AppError> {
    state.github.view_pr(&repo_path, url_or_number).await
}

#[tauri::command]
pub async fn list_viewed_prs(state: State<'_, AppState>, repo_path: String) -> Result<Vec<crate::github::types::ViewedPr>, AppError> {
    state.github.viewed_prs(&repo_path).await
}

#[tauri::command]
pub async fn refresh_viewed_prs(state: State<'_, AppState>, repo_path: String) -> Result<Vec<crate::github::types::ViewedPr>, AppError> {
    let prs = state.github.refresh_viewed_states(&repo_path).await?;
    let cutoff = chrono::Utc::now() - chrono::Duration::days(7);
    let mut kept = Vec::with_capacity(prs.len());
    for pr in prs {
        let ended = pr
            .ended_at
            .as_deref()
            .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
            .is_some_and(|at| at < cutoff);
        if ended {
            if let Ok(_held) = state.agents.close_review_copy(&repo_path, pr.number).await {
                if state.github.forget_viewed_pr(&repo_path, pr.number).await.is_ok() {
                    continue;
                }
            }
        }
        kept.push(pr);
    }
    Ok(kept)
}

#[tauri::command]
pub async fn close_viewed_pr(state: State<'_, AppState>, repo_path: String, number: u64) -> Result<(), AppError> {
    let _held = state.agents.close_review_copy(&repo_path, number).await?;
    state.github.forget_viewed_pr(&repo_path, number).await
}

#[tauri::command]
pub async fn adopt_viewed_pr(app: AppHandle, state: State<'_, AppState>, repo_path: String, number: u64) -> Result<bool, AppError> {
    let _held = match state.agents.close_review_copy(&repo_path, number).await {
        Ok(turn) => Some(turn),
        Err(error) if error.code == "busy" => return Ok(false),
        Err(error) => {
            tracing::warn!("could not remove the review copy of PR #{number}: {}", error.message);
            None
        }
    };
    state.github.adopt_viewed_pr(&repo_path, number).await?;
    let _ = app.emit("repo-changed", json!({ "repoPath": repo_path }));
    Ok(true)
}

#[tauri::command]
pub async fn get_pr(state: State<'_, AppState>, repo_path: String, number: u64) -> Result<PullRequest, AppError> {
    state.github.get_pr(&repo_path, number).await
}

#[tauri::command]
pub async fn checkout_pr(
    app: AppHandle,
    state: State<'_, AppState>,
    repo_path: String,
    url_or_number: String,
) -> Result<PullRequest, AppError> {
    let pr = state.github.checkout_pr(&repo_path, url_or_number).await?;
    let _ = app.emit("repo-changed", json!({ "repoPath": repo_path }));
    Ok(pr)
}

/// Moves the checked-out PR branch to the PR's latest head; `reset` allows a hard reset after a rebase.
#[tauri::command]
pub async fn update_pr_branch(
    app: AppHandle,
    state: State<'_, AppState>,
    repo_path: String,
    pr_number: u64,
    reset: bool,
) -> Result<(), AppError> {
    state.github.update_pr_branch(&repo_path, pr_number, reset).await?;
    let _ = app.emit("repo-changed", json!({ "repoPath": repo_path }));
    Ok(())
}

/// `git stash push --include-untracked -m <message>` (before switching branches).
#[tauri::command]
pub async fn git_stash_push(
    app: AppHandle,
    state: State<'_, AppState>,
    repo_path: String,
    message: String,
) -> Result<StashResult, AppError> {
    let result = state.github.stash_push(&repo_path, &message).await?;
    let _ = app.emit("repo-changed", json!({ "repoPath": repo_path }));
    Ok(result)
}

/// Pops the stash entry created by `git_stash_push` (matched by commit sha).
#[tauri::command]
pub async fn git_stash_restore(
    app: AppHandle,
    state: State<'_, AppState>,
    repo_path: String,
    sha: String,
) -> Result<(), AppError> {
    let result = state.github.stash_restore(&repo_path, &sha).await;
    let _ = app.emit("repo-changed", json!({ "repoPath": repo_path }));
    result
}

/// Moves local `branch` and, with `carry`, its uncommitted changes from the worktree at `from` to `to`. Holds both
/// folders against agent runs in every window while it works.
#[tauri::command]
pub async fn git_move_branch(
    app: AppHandle,
    state: State<'_, AppState>,
    from: String,
    to: String,
    branch: String,
    carry: bool,
    label: String,
) -> Result<crate::github::gitcli::BranchMove, AppError> {
    let busy = || AppError::new("busy", "An agent is working in one of these folders. Stop it first, then try again.");
    let _from = state.agents.try_hold_repo(&from).ok_or_else(busy)?;
    let _to = state.agents.try_hold_repo(&to).ok_or_else(busy)?;
    let result = crate::github::gitcli::move_branch(&from, &to, &branch, carry, &label).await;
    for repo_path in [&from, &to] {
        let _ = app.emit("repo-changed", json!({ "repoPath": repo_path }));
    }
    result
}

/// The PRs among `heads` whose branch is checked out in another worktree of `repo_path`.
#[tauri::command]
pub async fn git_held_prs(state: State<'_, AppState>, repo_path: String, heads: Vec<PrHead>) -> Result<Vec<HeldPr>, AppError> {
    state.github.held_prs(&repo_path, heads).await
}

/// Switches to a local branch (or commit); refuses when tracked files are dirty (code `dirty`).
#[tauri::command]
pub async fn git_checkout(
    app: AppHandle,
    state: State<'_, AppState>,
    repo_path: String,
    target: String,
) -> Result<(), AppError> {
    state.github.checkout(&repo_path, &target).await?;
    let _ = app.emit("repo-changed", json!({ "repoPath": repo_path }));
    Ok(())
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn push_review(
    app: AppHandle,
    state: State<'_, AppState>,
    repo_path: String,
    session_id: String,
    pr_number: u64,
    event: Option<ReviewEvent>,
    body: Option<String>,
    thread_ids: Option<Vec<String>>,
    review_id: Option<String>,
    pending_action: Option<GithubPendingAction>,
) -> Result<PushResult, AppError> {
    let review = match &review_id {
        Some(id) => Some(state.store.get_review(id)?),
        None => None,
    };
    let event = event
        .or_else(|| review.as_ref().and_then(|r| r.verdict).map(ReviewEvent::from))
        .unwrap_or(ReviewEvent::Comment);
    let body = body
        .filter(|b| !b.trim().is_empty())
        .or_else(|| review.map(|r| r.body));
    let result = state
        .github
        .push_review(&repo_path, &session_id, pr_number, event, body, thread_ids, review_id, pending_action)
        .await;
    if let Err(e) = &result {
        tracing::warn!("push_review #{pr_number} failed: [{}] {}", e.code, e.message);
    }
    if let Ok(pushed) = &result {
        if !pushed.dry_run {
            for session_id in state.store.resolve_promoted_sources(&pushed.posted_thread_ids).unwrap_or_default() {
                emit_threads_changed(&app, &session_id);
            }
        }
    }
    emit_repo_threads_changed(&app, &state, &repo_path);
    result
}

#[tauri::command]
pub async fn pull_review(
    app: AppHandle,
    state: State<'_, AppState>,
    repo_path: String,
    session_id: String,
    pr_number: u64,
) -> Result<PullResult, AppError> {
    let result = state.github.pull_review(&repo_path, &session_id, pr_number).await;
    emit_repo_threads_changed(&app, &state, &repo_path);
    result
}

/// Open unsynced threads from all of the repo's sessions that can be pushed to the PR.
#[tauri::command]
pub async fn github_pushable_threads(
    state: State<'_, AppState>,
    repo_path: String,
    pr_number: u64,
) -> Result<Vec<Thread>, AppError> {
    state.github.pushable_threads(&repo_path, pr_number).await
}

/// Your comments not yet on GitHub (drafts + local threads from every view), each postable or with a reason.
#[tauri::command]
pub async fn github_review_candidates(
    state: State<'_, AppState>,
    repo_path: String,
    pr_number: u64,
) -> Result<ReviewCandidates, AppError> {
    state.github.review_candidates(&repo_path, pr_number).await
}

fn emit_repo_threads_changed(app: &AppHandle, state: &AppState, repo_path: &str) {
    let sessions = crate::github::db::list_repo_sessions(&state.store, repo_path).unwrap_or_default();
    for (session_id, _) in sessions {
        emit_threads_changed(app, &session_id);
    }
}

#[tauri::command]
pub async fn github_reply(
    app: AppHandle,
    state: State<'_, AppState>,
    thread_id: String,
    body: String,
) -> Result<Thread, AppError> {
    let thread = state.github.reply(&thread_id, body).await?;
    emit_threads_changed(&app, &thread.session_id);
    Ok(thread)
}

#[tauri::command]
pub async fn github_set_resolved(
    app: AppHandle,
    state: State<'_, AppState>,
    thread_id: String,
    resolved: bool,
) -> Result<Thread, AppError> {
    let thread = state.github.set_resolved(&thread_id, resolved).await?;
    emit_threads_changed(&app, &thread.session_id);
    Ok(thread)
}

/// Clones a repository URL (or `owner/repo`) into a new folder inside `parent`.
#[tauri::command]
pub async fn git_clone(parent: String, url: String) -> Result<String, AppError> {
    crate::github::gitcli::clone(&parent, &url).await
}
