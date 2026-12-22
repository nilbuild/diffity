use std::future::Future;
use std::pin::Pin;

use crate::agents::types::{Chat, ChatMessage};
use crate::core::types::{
    AuthorType, DiffResult, Guide, NewThread, Review, ReviewSession, Side, SummaryDraft, Thread, ThreadStatus,
};
use crate::core::Result;

pub type BoxFut<'a, T> = Pin<Box<dyn Future<Output = Result<T>> + Send + 'a>>;

/// Review data the MCP tools operate on. Implemented over `crate::core` in production and faked in tests.
pub trait ReviewBackend: Send + Sync + 'static {
    fn session(&self, session_id: &str) -> BoxFut<'_, ReviewSession>;
    fn get_or_create_session(&self, repo_path: &str, r#ref: &str) -> BoxFut<'_, ReviewSession>;
    fn diff(&self, repo_path: &str, r#ref: &str) -> BoxFut<'_, DiffResult>;
    /// Number of lines of `path` on `side`, `None` when the file does not exist on that side.
    fn side_line_count(
        &self,
        repo_path: &str,
        r#ref: &str,
        path: &str,
        old_path: Option<&str>,
        side: Side,
    ) -> BoxFut<'_, Option<u32>>;
    fn list_threads(
        &self,
        session_id: &str,
        status: Option<ThreadStatus>,
    ) -> BoxFut<'_, Vec<Thread>>;
    /// Every thread in every review session of a repo, with its session, most recently updated first.
    fn repo_threads(&self, repo_path: &str) -> BoxFut<'_, Vec<(ReviewSession, Thread)>>;
    fn find_thread(&self, session_id: &str, id_or_prefix: &str) -> BoxFut<'_, Thread>;
    /// Thread by full id in any session (includes pending drafts; callers filter).
    fn get_thread(&self, thread_id: &str) -> BoxFut<'_, Thread>;
    fn get_review(&self, review_id: &str) -> BoxFut<'_, Review>;
    fn create_thread(&self, input: NewThread) -> BoxFut<'_, Thread>;
    fn add_reply(
        &self,
        thread_id: &str,
        body: &str,
        author_type: AuthorType,
        author_name: &str,
    ) -> BoxFut<'_, Thread>;
    /// Replaces the session's guide.
    fn save_guide(&self, guide: Guide) -> BoxFut<'_, ()>;
    fn save_summary_draft(&self, draft: SummaryDraft) -> BoxFut<'_, ()>;
    fn range_views(&self, repo_path: &str) -> BoxFut<'_, Vec<String>>;
    fn chats(&self, repo_path: &str, r#ref: Option<&str>) -> BoxFut<'_, Vec<Chat>>;
    fn chat_messages(&self, chat_id: &str) -> BoxFut<'_, Vec<ChatMessage>>;
    fn set_thread_status(
        &self,
        thread_id: &str,
        status: ThreadStatus,
        summary: Option<&str>,
        author_name: &str,
    ) -> BoxFut<'_, Thread>;
    /// A reviewer's thread the agent handled: stays open for the reviewer to check and resolve.
    fn mark_addressed(&self, thread_id: &str, summary: Option<&str>, author_name: &str) -> BoxFut<'_, Thread>;
}
