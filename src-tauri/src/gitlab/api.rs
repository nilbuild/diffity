//! GitLab's REST API mapped onto the types the pull-request code already works with (`PrNode`, `RemoteThread`…).
use std::collections::HashMap;

use serde_json::{json, Value};

use crate::core::types::Side;
use crate::core::{AppError, Result};
use crate::github::graphql::{Actor, CommitInner, CommitNode, Connection, PrNode, RemoteComment, RemoteThread, RepoRef, Rollup, TotalCount};
use crate::github::remote::RepoSlug;
use crate::github::types::{CreatedPr, InboxPullRequest, PrInbox};
use crate::gitlab::glab::{self, encode};

/// Pages of 100 read from one list endpoint before giving up (discussions, changed files).
const MAX_PAGES: usize = 20;
const THREAD_PREFIX: &str = "gitlab:";

fn text(value: &Value, key: &str) -> String {
    value[key].as_str().unwrap_or_default().to_string()
}

fn mr_path(slug: &RepoSlug, iid: u64) -> String {
    format!("projects/{}/merge_requests/{iid}", encode(&slug.full_name()))
}

/// `OPEN`, `MERGED` or `CLOSED`, as GitHub names them.
pub fn state_name(state: &str) -> &'static str {
    match state {
        "opened" => "OPEN",
        "merged" => "MERGED",
        _ => "CLOSED",
    }
}

fn pipeline_state(status: &str) -> Option<&'static str> {
    match status {
        "success" => Some("SUCCESS"),
        "failed" => Some("FAILURE"),
        "canceled" | "canceling" => Some("ERROR"),
        "skipped" | "manual" => None,
        "" => None,
        _ => Some("PENDING"),
    }
}

fn is_bot(author: &Value) -> bool {
    author["bot"].as_bool().unwrap_or(false) || author["username"].as_str().is_some_and(|name| name.contains("_bot_") || name.ends_with("_bot"))
}

fn actor(author: &Value) -> Option<Actor> {
    let login = author["username"].as_str()?.to_string();
    Some(Actor { login, typename: Some(if is_bot(author) { "Bot" } else { "User" }.to_string()) })
}

/// A merge request (list or single form) as a `PrNode`. `project` is the target project's path; the head
/// repository is filled in only when the source branch lives in that same project.
pub fn mr_to_node(mr: &Value, project: &str) -> PrNode {
    let same_project = mr["source_project_id"].as_u64().is_some() && mr["source_project_id"] == mr["target_project_id"];
    let pipeline = mr["head_pipeline"]["status"].as_str().or_else(|| mr["pipeline"]["status"].as_str()).unwrap_or("");
    let commits = pipeline_state(pipeline).map(|state| Connection {
        nodes: vec![Some(CommitNode { commit: Some(CommitInner { status_check_rollup: Some(Rollup { state: state.to_string(), contexts: Some(TotalCount { total_count: 1 }) }) }) })],
        page_info: None,
    });
    let review_decision = match mr["detailed_merge_status"].as_str() {
        Some("not_approved") => Some("REVIEW_REQUIRED".to_string()),
        Some("requested_changes") => Some("CHANGES_REQUESTED".to_string()),
        _ => None,
    };
    let web_url = text(mr, "web_url");
    let project_url = web_url.split("/-/merge_requests/").next().unwrap_or_default().to_string();
    PrNode {
        id: mr["id"].as_u64().map(|id| id.to_string()).unwrap_or_default(),
        number: mr["iid"].as_u64().unwrap_or(0),
        title: text(mr, "title"),
        url: web_url,
        state: state_name(mr["state"].as_str().unwrap_or("")).to_string(),
        is_draft: mr["draft"].as_bool().or_else(|| mr["work_in_progress"].as_bool()).unwrap_or(false),
        author: actor(&mr["author"]),
        base_ref_name: text(mr, "target_branch"),
        head_ref_name: text(mr, "source_branch"),
        head_ref_oid: text(mr, "sha"),
        review_decision,
        body: mr["description"].as_str().map(str::to_string),
        head_repository: same_project.then(|| RepoRef { name_with_owner: project.to_string(), url: Some(project_url) }),
        commits,
        created_at: mr["created_at"].as_str().map(str::to_string),
        review_threads: None,
        updated_at: mr["updated_at"].as_str().map(str::to_string),
        additions: None,
        deletions: None,
        changed_files: mr["changes_count"].as_str().and_then(|count| count.trim_end_matches('+').parse().ok()),
        is_cross_repository: Some(!same_project),
        maintainer_can_modify: mr["allow_collaboration"].as_bool().or_else(|| mr["allow_maintainer_to_push"].as_bool()),
    }
}

/// One merge request with its approval state and, for a fork, the source project.
pub async fn fetch_mr(host: &str, slug: &RepoSlug, iid: u64) -> Result<PrNode> {
    let path = mr_path(slug, iid);
    let approvals_path = format!("{path}/approvals");
    let diffs_path = format!("{path}/diffs?per_page={}", glab::PER_PAGE);
    let (mr, approvals, diffs) = tokio::join!(glab::get(host, &path), glab::get(host, &approvals_path), glab::get(host, &diffs_path));
    let mr = mr.map_err(|e| if e.code == "not_found" { AppError::not_found(format!("MR !{iid} not found in {}", slug.full_name())) } else { e })?;
    let mut node = mr_to_node(&mr, &slug.full_name());
    if let Ok(approvals) = approvals {
        let approved_by = approvals["approved_by"].as_array().map(Vec::len).unwrap_or(0);
        if approved_by > 0 && approvals["approved"].as_bool().unwrap_or(true) && node.review_decision.as_deref() != Some("CHANGES_REQUESTED") {
            node.review_decision = Some("APPROVED".to_string());
        }
    }
    // GitLab reports no line counts, so they are counted from the diff (its first 100 files).
    if let Ok(Value::Array(files)) = diffs {
        let (mut added, mut removed) = (0u32, 0u32);
        for file in &files {
            for (old, new) in line_pairs(file["diff"].as_str().unwrap_or_default()) {
                match (old, new) {
                    (None, Some(_)) => added += 1,
                    (Some(_), None) => removed += 1,
                    _ => {}
                }
            }
        }
        node.additions = Some(added);
        node.deletions = Some(removed);
        if node.changed_files.is_none() {
            node.changed_files = Some(files.len() as u32);
        }
    }
    if node.head_repository.is_none() {
        if let Some(source) = mr["source_project_id"].as_u64() {
            if let Ok(project) = glab::get(host, &format!("projects/{source}")).await {
                if let Some(name) = project["path_with_namespace"].as_str() {
                    node.head_repository = Some(RepoRef { name_with_owner: name.to_string(), url: project["web_url"].as_str().map(str::to_string) });
                }
            }
        }
    }
    Ok(node)
}

pub async fn mr_state(host: &str, slug: &RepoSlug, iid: u64) -> Result<String> {
    let mr = glab::get(host, &mr_path(slug, iid)).await?;
    Ok(state_name(mr["state"].as_str().unwrap_or("")).to_string())
}

fn nodes(rows: Value, project: &str) -> Vec<PrNode> {
    rows.as_array().map(|rows| rows.iter().map(|mr| mr_to_node(mr, project)).collect()).unwrap_or_default()
}

/// The 30 most recently updated open merge requests of a project.
pub async fn list_open(host: &str, slug: &RepoSlug) -> Result<Vec<PrNode>> {
    let project = slug.full_name();
    let path = format!("projects/{}/merge_requests?state=opened&order_by=updated_at&sort=desc&per_page=30", encode(&project));
    Ok(nodes(glab::get(host, &path).await?, &project))
}

/// Merge requests from `branch` in any state, most recently updated first.
pub async fn by_branch(host: &str, slug: &RepoSlug, branch: &str) -> Result<Vec<PrNode>> {
    let project = slug.full_name();
    let path = format!("projects/{}/merge_requests?source_branch={}&order_by=updated_at&sort=desc&per_page=20", encode(&project), encode(branch));
    Ok(nodes(glab::get(host, &path).await?, &project))
}

/// A file of the merge request's diff, as GitLab computed it.
#[derive(Debug, Clone)]
pub struct MrFile {
    pub old_path: String,
    pub new_path: String,
    pub diff: String,
}

pub async fn mr_files(host: &str, slug: &RepoSlug, iid: u64) -> Result<Vec<MrFile>> {
    let rows = glab::get_all(host, &format!("{}/diffs", mr_path(slug, iid)), MAX_PAGES).await?;
    Ok(rows.iter().map(|row| MrFile { old_path: text(row, "old_path"), new_path: text(row, "new_path"), diff: text(row, "diff") }).collect())
}

/// The three commits a diff comment is anchored to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffRefs {
    pub base_sha: String,
    pub start_sha: String,
    pub head_sha: String,
}

pub async fn diff_refs(host: &str, slug: &RepoSlug, iid: u64) -> Result<DiffRefs> {
    let mr = glab::get(host, &mr_path(slug, iid)).await?;
    let refs = &mr["diff_refs"];
    let (Some(base), Some(start), Some(head)) = (refs["base_sha"].as_str(), refs["start_sha"].as_str(), refs["head_sha"].as_str()) else {
        return Err(AppError::new("gitlab", format!("GitLab has no diff for MR !{iid} yet")));
    };
    Ok(DiffRefs { base_sha: base.to_string(), start_sha: start.to_string(), head_sha: head.to_string() })
}

/// The (old, new) line numbers of every line in a unified diff's hunks: both for context, one for added or removed.
pub fn line_pairs(diff: &str) -> Vec<(Option<u32>, Option<u32>)> {
    let mut pairs = Vec::new();
    let (mut old, mut new) = (0u32, 0u32);
    let mut in_hunk = false;
    for line in diff.lines() {
        if let Some(rest) = line.strip_prefix("@@ -") {
            let mut parts = rest.split(' ');
            let start = |part: Option<&str>| part.and_then(|p| p.trim_start_matches('+').split(',').next()?.parse::<u32>().ok());
            let (Some(o), Some(n)) = (start(parts.next()), start(parts.next())) else {
                in_hunk = false;
                continue;
            };
            (old, new, in_hunk) = (o, n, true);
            continue;
        }
        if !in_hunk {
            continue;
        }
        match line.as_bytes().first() {
            Some(b'+') => {
                pairs.push((None, Some(new)));
                new += 1;
            }
            Some(b'-') => {
                pairs.push((Some(old), None));
                old += 1;
            }
            Some(b'\\') => {}
            _ => {
                pairs.push((Some(old), Some(new)));
                old += 1;
                new += 1;
            }
        }
    }
    pairs
}

/// The `position` of a comment on `line` of `side`, or `None` when that line isn't in GitLab's diff of the file.
pub fn position(refs: &DiffRefs, file: &MrFile, side: Side, line: u32) -> Option<Value> {
    let (old, new) = line_pairs(&file.diff).into_iter().find(|(old, new)| match side {
        Side::Old => *old == Some(line),
        Side::New => *new == Some(line),
    })?;
    let mut position = json!({
        "position_type": "text",
        "base_sha": refs.base_sha,
        "start_sha": refs.start_sha,
        "head_sha": refs.head_sha,
        "old_path": file.old_path,
        "new_path": file.new_path,
    });
    if let Some(old) = old {
        position["old_line"] = json!(old);
    }
    if let Some(new) = new {
        position["new_line"] = json!(new);
    }
    Some(position)
}

/// A discussion's address, stored as the thread's remote id so replies and resolves need no repository lookup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadRef {
    pub host: String,
    pub project: String,
    pub iid: u64,
    pub discussion: String,
}

impl ThreadRef {
    pub fn encode(&self) -> String {
        format!("{THREAD_PREFIX}{}|{}|{}|{}", self.host, self.project, self.iid, self.discussion)
    }

    pub fn parse(id: &str) -> Option<ThreadRef> {
        let mut parts = id.strip_prefix(THREAD_PREFIX)?.split('|');
        let (host, project, iid, discussion) = (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
        Some(ThreadRef { host: host.to_string(), project: project.to_string(), iid: iid.parse().ok()?, discussion: discussion.to_string() })
    }

    fn path(&self) -> String {
        format!("projects/{}/merge_requests/{}/discussions/{}", encode(&self.project), self.iid, encode(&self.discussion))
    }
}

fn remote_comment(note: &Value) -> RemoteComment {
    RemoteComment {
        database_id: note["id"].as_i64(),
        body: text(note, "body"),
        created_at: text(note, "created_at"),
        author: actor(&note["author"]),
        pull_request_review: None,
    }
}

/// A diff discussion as a review thread; `None` for general comments, image comments and system notes.
pub fn discussion_to_thread(discussion: &Value, host: &str, project: &str, iid: u64) -> Option<(RemoteThread, Vec<RemoteComment>)> {
    let notes: Vec<&Value> = discussion["notes"].as_array()?.iter().filter(|note| !note["system"].as_bool().unwrap_or(false)).collect();
    let first = notes.first()?;
    let position = &first["position"];
    if first["type"].as_str() != Some("DiffNote") || position["position_type"].as_str().unwrap_or("text") != "text" {
        return None;
    }
    let line_of = |value: &Value, key: &str| value[key].as_u64().map(|n| n as u32);
    let (new_line, old_line) = (line_of(position, "new_line"), line_of(position, "old_line"));
    let (side, line, path, key) = match (new_line, old_line) {
        (Some(new), _) => ("RIGHT", new, text(position, "new_path"), "new_line"),
        (None, Some(old)) => ("LEFT", old, text(position, "old_path"), "old_line"),
        (None, None) => return None,
    };
    let start_line = line_of(&position["line_range"]["start"], key).filter(|start| *start < line);
    let resolvable: Vec<&&Value> = notes.iter().filter(|note| note["resolvable"].as_bool().unwrap_or(false)).collect();
    let is_resolved = !resolvable.is_empty() && resolvable.iter().all(|note| note["resolved"].as_bool().unwrap_or(false));
    let id = ThreadRef { host: host.to_string(), project: project.to_string(), iid, discussion: text(discussion, "id") }.encode();
    let thread = RemoteThread {
        id,
        is_resolved,
        is_outdated: false,
        path,
        line: Some(line),
        start_line,
        original_line: Some(line),
        original_start_line: start_line,
        diff_side: Some(side.to_string()),
        start_diff_side: start_line.map(|_| side.to_string()),
        comments: Connection { nodes: Vec::new(), page_info: None },
    };
    Some((thread, notes.into_iter().map(remote_comment).collect()))
}

/// Every diff discussion of a merge request, with its comments.
pub async fn discussions(host: &str, slug: &RepoSlug, iid: u64) -> Result<Vec<(RemoteThread, Vec<RemoteComment>)>> {
    let project = slug.full_name();
    let rows = glab::get_all(host, &format!("{}/discussions", mr_path(slug, iid)), MAX_PAGES).await?;
    Ok(rows.iter().filter_map(|row| discussion_to_thread(row, host, &project, iid)).collect())
}

/// Replies in a discussion; returns the new note's id.
pub async fn reply(thread: &ThreadRef, body: &str) -> Result<Option<i64>> {
    let note = glab::api(&thread.host, "POST", &format!("{}/notes", thread.path()), Some(&json!({ "body": body }))).await?;
    Ok(note["id"].as_i64())
}

pub async fn set_resolved(thread: &ThreadRef, resolved: bool) -> Result<()> {
    glab::api(&thread.host, "PUT", &thread.path(), Some(&json!({ "resolved": resolved }))).await?;
    Ok(())
}

/// Starts a diff discussion; returns the thread's remote id and its first note's id.
pub async fn create_discussion(host: &str, slug: &RepoSlug, iid: u64, body: &str, position: &Value) -> Result<(String, Option<i64>)> {
    let created = glab::api(host, "POST", &format!("{}/discussions", mr_path(slug, iid)), Some(&json!({ "body": body, "position": position }))).await?;
    let discussion = created["id"].as_str().ok_or_else(|| AppError::new("gitlab", "GitLab did not return the new discussion"))?;
    let id = ThreadRef { host: host.to_string(), project: slug.full_name(), iid, discussion: discussion.to_string() }.encode();
    Ok((id, created["notes"][0]["id"].as_i64()))
}

/// Adds a general comment to the merge request; returns a link to it.
pub async fn add_note(host: &str, slug: &RepoSlug, iid: u64, body: &str, mr_url: &str) -> Result<Option<String>> {
    let note = glab::api(host, "POST", &format!("{}/notes", mr_path(slug, iid)), Some(&json!({ "body": body }))).await?;
    Ok(note["id"].as_i64().map(|id| format!("{mr_url}#note_{id}")))
}

pub async fn approve(host: &str, slug: &RepoSlug, iid: u64, head_sha: &str) -> Result<()> {
    glab::api(host, "POST", &format!("{}/approve", mr_path(slug, iid)), Some(&json!({ "sha": head_sha }))).await?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
/// Opens a merge request from `branch` of `head` into `base` of `target` (the same project unless `head` is a fork).
pub async fn create_mr(host: &str, target: &RepoSlug, head: &RepoSlug, branch: &str, base: &str, title: &str, body: &str, draft: bool) -> Result<CreatedPr> {
    let title = if draft && !title.to_ascii_lowercase().starts_with("draft:") { format!("Draft: {title}") } else { title.to_string() };
    let mut input = json!({ "source_branch": branch, "target_branch": base, "title": title, "description": body });
    if !head.matches(target) {
        let project = glab::get(host, &format!("projects/{}", encode(&target.full_name()))).await?;
        input["target_project_id"] = project["id"].clone();
    }
    let created = glab::api(host, "POST", &format!("projects/{}/merge_requests", encode(&head.full_name())), Some(&input)).await?;
    let number = created["iid"].as_i64().ok_or_else(|| AppError::internal("GitLab didn't return the new merge request"))?;
    Ok(CreatedPr { number, url: text(&created, "web_url") })
}

fn inbox_row(mr: &Value) -> InboxPullRequest {
    let project = mr["references"]["full"].as_str().and_then(|full| full.rsplit_once('!')).map(|(project, _)| project.to_string()).unwrap_or_default();
    let node = mr_to_node(mr, &project);
    let check_count = u32::from(node.commits.is_some());
    InboxPullRequest { pr: node.to_pull_request(), repo: project, comment_count: mr["user_notes_count"].as_u64().unwrap_or(0) as u32, check_count }
}

/// Open merge requests on `host` that involve `user`: to review, assigned and authored.
pub async fn inbox(host: &str, user: &str) -> Result<PrInbox> {
    let list = |filter: String| async move {
        let path = format!("merge_requests?state=opened&order_by=updated_at&sort=desc&per_page=50&non_archived=true&{filter}");
        glab::get(host, &path).await.map(|rows| rows.as_array().map(|rows| rows.iter().map(inbox_row).collect::<Vec<_>>()).unwrap_or_default())
    };
    let (review, assigned, authored) = tokio::join!(
        list(format!("scope=all&reviewer_username={}", encode(user))),
        list("scope=assigned_to_me".to_string()),
        list("scope=created_by_me".to_string()),
    );
    let review = review?;
    Ok(PrInbox { review_direct: review.clone(), review_requested: review, assigned: assigned?, authored: authored? })
}

/// Changed files by their new path, for building comment positions.
pub fn files_by_path(files: &[MrFile]) -> HashMap<&str, &MrFile> {
    files.iter().map(|file| (file.new_path.as_str(), file)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slug() -> RepoSlug {
        RepoSlug { owner: "group/sub".into(), name: "proj".into() }
    }

    #[test]
    fn maps_a_merge_request() {
        let mr = json!({
            "id": 900, "iid": 12, "title": "Add x", "web_url": "https://gitlab.com/group/sub/proj/-/merge_requests/12",
            "state": "opened", "draft": true, "author": { "username": "mira" }, "target_branch": "main", "source_branch": "feat",
            "sha": "abc", "description": "hi", "source_project_id": 5, "target_project_id": 5, "changes_count": "3",
            "detailed_merge_status": "not_approved", "head_pipeline": { "status": "running" }, "allow_collaboration": true,
            "created_at": "2024-01-01T00:00:00Z", "updated_at": "2024-01-02T00:00:00Z"
        });
        let pr = mr_to_node(&mr, &slug().full_name()).to_pull_request();
        assert_eq!((pr.number, pr.state.as_str(), pr.is_draft, pr.author.as_str()), (12, "OPEN", true, "mira"));
        assert_eq!((pr.base_ref.as_str(), pr.head_ref.as_str(), pr.head_sha.as_str()), ("main", "feat", "abc"));
        assert_eq!(pr.review_decision.as_deref(), Some("REVIEW_REQUIRED"));
        assert_eq!(pr.checks.as_deref(), Some("PENDING"));
        assert_eq!(pr.head_repo.as_deref(), Some("group/sub/proj"));
        assert_eq!((pr.is_cross_repository, pr.changed_files), (false, 3));

        let fork = json!({ "iid": 1, "state": "merged", "source_project_id": 9, "target_project_id": 5 });
        let node = mr_to_node(&fork, "group/sub/proj");
        assert_eq!((node.state.as_str(), node.is_cross_repository, node.head_repository.is_none()), ("MERGED", Some(true), true));
        assert_eq!(state_name("locked"), "CLOSED");
    }

    const DIFF: &str = "@@ -1,4 +1,5 @@\n a\n-b\n+B\n+new\n c\n d\n\\ No newline at end of file\n@@ -10,2 +11,2 @@ fn x\n e\n-f\n+F\n";

    #[test]
    fn pairs_lines_across_hunks() {
        assert_eq!(
            line_pairs(DIFF),
            vec![
                (Some(1), Some(1)),
                (Some(2), None),
                (None, Some(2)),
                (None, Some(3)),
                (Some(3), Some(4)),
                (Some(4), Some(5)),
                (Some(10), Some(11)),
                (Some(11), None),
                (None, Some(12)),
            ]
        );
    }

    #[test]
    fn builds_positions_for_each_kind_of_line() {
        let refs = DiffRefs { base_sha: "b".into(), start_sha: "s".into(), head_sha: "h".into() };
        let file = MrFile { old_path: "old.rs".into(), new_path: "new.rs".into(), diff: DIFF.into() };
        let added = position(&refs, &file, Side::New, 3).unwrap();
        assert_eq!((added["new_line"].as_u64(), added.get("old_line")), (Some(3), None));
        assert_eq!((added["old_path"].as_str(), added["new_path"].as_str(), added["head_sha"].as_str()), (Some("old.rs"), Some("new.rs"), Some("h")));
        let removed = position(&refs, &file, Side::Old, 2).unwrap();
        assert_eq!((removed["old_line"].as_u64(), removed.get("new_line")), (Some(2), None));
        let context = position(&refs, &file, Side::New, 4).unwrap();
        assert_eq!((context["old_line"].as_u64(), context["new_line"].as_u64()), (Some(3), Some(4)));
        let context_old = position(&refs, &file, Side::Old, 3).unwrap();
        assert_eq!((context_old["old_line"].as_u64(), context_old["new_line"].as_u64()), (Some(3), Some(4)));
        assert!(position(&refs, &file, Side::New, 8).is_none());
    }

    #[test]
    fn thread_ids_round_trip() {
        let thread = ThreadRef { host: "gitlab.com".into(), project: "group/sub/proj".into(), iid: 12, discussion: "abc123".into() };
        assert_eq!(thread.encode(), "gitlab:gitlab.com|group/sub/proj|12|abc123");
        assert_eq!(ThreadRef::parse(&thread.encode()), Some(thread));
        assert_eq!(ThreadRef::parse("PRRT_kwDO"), None);
    }

    #[test]
    fn maps_diff_discussions_only() {
        let diff = json!({ "id": "d1", "notes": [
            { "id": 1, "type": "DiffNote", "body": "why?", "created_at": "t1", "system": false, "resolvable": true, "resolved": true,
              "author": { "username": "mira" },
              "position": { "position_type": "text", "old_path": "a.rs", "new_path": "a.rs", "old_line": null, "new_line": 9,
                            "line_range": { "start": { "new_line": 7 }, "end": { "new_line": 9 } } } },
            { "id": 2, "type": "DiffNote", "body": "resolved", "created_at": "t2", "system": true, "author": { "username": "mira" } },
            { "id": 3, "type": "DiffNote", "body": "done", "created_at": "t3", "system": false, "resolvable": true, "resolved": true,
              "author": { "username": "project_5_bot_x", "bot": true } }
        ] });
        let (thread, comments) = discussion_to_thread(&diff, "gitlab.com", "g/p", 4).unwrap();
        assert_eq!(thread.id, "gitlab:gitlab.com|g/p|4|d1");
        assert_eq!((thread.path.as_str(), thread.line, thread.start_line, thread.diff_side.as_deref(), thread.is_resolved), ("a.rs", Some(9), Some(7), Some("RIGHT"), true));
        assert_eq!(comments.iter().map(|c| c.database_id).collect::<Vec<_>>(), vec![Some(1), Some(3)]);
        assert_eq!(comments[1].author.as_ref().and_then(|a| a.typename.as_deref()), Some("Bot"));

        let removed = json!({ "id": "d2", "notes": [{ "id": 5, "type": "DiffNote", "body": "x", "created_at": "t", "resolvable": true, "resolved": false,
            "author": { "username": "a" }, "position": { "position_type": "text", "old_path": "old.rs", "new_path": "new.rs", "old_line": 3, "new_line": null } }] });
        let (thread, _) = discussion_to_thread(&removed, "h", "g/p", 4).unwrap();
        assert_eq!((thread.path.as_str(), thread.line, thread.diff_side.as_deref(), thread.is_resolved), ("old.rs", Some(3), Some("LEFT"), false));

        let general = json!({ "id": "d3", "notes": [{ "id": 6, "type": "DiscussionNote", "body": "x", "created_at": "t", "author": { "username": "a" } }] });
        assert!(discussion_to_thread(&general, "h", "g/p", 4).is_none());
    }

    #[test]
    fn reads_inbox_rows() {
        let mr = json!({ "iid": 7, "state": "opened", "user_notes_count": 4, "references": { "full": "group/sub/proj!7" },
            "source_project_id": 1, "target_project_id": 1, "web_url": "https://h/group/sub/proj/-/merge_requests/7" });
        let row = inbox_row(&mr);
        assert_eq!((row.repo.as_str(), row.comment_count, row.pr.number, row.pr.head_repo.as_deref()), ("group/sub/proj", 4, 7, Some("group/sub/proj")));
    }
}
