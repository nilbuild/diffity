use crate::core::types::Side;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum AgentMode {
    Ask,
    Review,
    Resolve,
    Edit,
    /// A task run in its own worktree: edits inside the task folder need no approval.
    Task,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct AgentInfo {
    pub id: String,
    pub name: String,
    pub installed: bool,
    pub binary_path: Option<String>,
    pub authenticated: Option<bool>,
    pub note: Option<String>,
}

/// Model and thinking effort for one run. `None` keeps the agent's own setting.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RunModel {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ConfigChoice {
    pub value: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ModelChoice {
    pub value: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Thinking effort levels this model takes; empty when it has none.
    #[serde(default)]
    pub efforts: Vec<ConfigChoice>,
}

/// The models an agent offers, as it reported them in a session.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ModelCatalog {
    pub models: Vec<ModelChoice>,
    /// The model the agent picks on its own (the user's own setting).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_model: Option<String>,
    pub fetched_at: String,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum LinkReason {
    Group,
    Mentioned,
}

/// Another project the agent may read during a run: one in the same group as the repo, or one the user mentioned.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LinkedProject {
    pub path: String,
    pub name: String,
    pub reason: LinkReason,
}

/// A review, fix or guide that ran in the chat's view since the user's last message, with the reply it ended on.
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct EarlierRun {
    pub title: String,
    pub summary: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ContextChip {
    pub file_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side: Option<Side>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_line: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_line: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snippet: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum AgentAction {
    Chat,
    Review {
        #[serde(rename = "ref")]
        r#ref: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        focus: Option<String>,
        /// Free-form guidance from the user, prioritised over the generic checklist.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        instructions: Option<String>,
        /// Limit the review (and `get_diff`) to these files. Empty or absent means the whole diff.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        paths: Vec<String>,
    },
    Resolve {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thread_id: Option<String>,
        /// A chosen batch of threads; empty means `thread_id` alone, or every open thread.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        thread_ids: Vec<String>,
        /// An overall note from the user sent with the batch.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
    },
    Explain {
        path: String,
    },
    Summarize {
        #[serde(rename = "ref")]
        r#ref: String,
    },
    /// Write a reading guide for a diff and save it with `set_guide`.
    Guide {
        #[serde(rename = "ref")]
        r#ref: String,
        /// The pull request the diff belongs to, when there is one: its intent hints at the chapters.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        description: Option<String>,
    },
    /// Address one thread (e.g. after an `@claude` mention): answer via `reply`, or change code and `resolve`.
    Thread {
        thread_id: String,
    },
    /// Address every thread of a submitted review plus its summary body.
    ReviewFeedback {
        review_id: String,
    },
}

impl AgentAction {
    /// Actions that may edit files and must run in a chat whose mode allows writes (`resolve` / `edit`).
    pub fn needs_write_mode(&self) -> bool {
        matches!(
            self,
            AgentAction::Thread { .. } | AgentAction::ReviewFeedback { .. }
        )
    }
}

/// A conversation is a chat you type in, turn after turn; a run is one review, fix or guide.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum ChatKind {
    #[default]
    Run,
    Conversation,
}

/// How a message reached a conversation the agent was still working on: sent to steer it, or an edited version of
/// the message it was working on. The agent is told it was stopped for it; the saved text stays what was typed.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum SentAs {
    Steer,
    Edit,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct StartChat {
    pub repo_path: String,
    pub agent_id: String,
    pub mode: AgentMode,
    pub session_id: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub kind: ChatKind,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Chat {
    pub id: String,
    pub repo_path: String,
    pub agent_id: String,
    pub mode: AgentMode,
    pub title: String,
    pub created_at: String,
    pub updated_at: String,
    /// The view the chat's review session belongs to, when it has one.
    #[serde(rename = "ref", default, skip_serializing_if = "Option::is_none")]
    pub r#ref: Option<String>,
    #[serde(default)]
    pub kind: ChatKind,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct PlanEntry {
    pub content: String,
    pub status: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct PermissionOption {
    pub id: String,
    pub name: String,
    pub kind: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct PermissionDiff {
    pub path: String,
    pub old_text: Option<String>,
    pub new_text: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum AgentEvent {
    Text {
        message_id: String,
        delta: String,
    },
    Thought {
        delta: String,
    },
    ToolCall {
        id: String,
        title: String,
        kind: String,
        status: String,
        locations: Vec<String>,
    },
    ToolCallUpdate {
        id: String,
        status: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        kind: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        locations: Option<Vec<String>>,
    },
    Plan {
        entries: Vec<PlanEntry>,
    },
    PermissionRequest {
        request_id: String,
        title: String,
        options: Vec<PermissionOption>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        diff: Option<PermissionDiff>,
    },
    Done {
        stop_reason: String,
    },
    Error {
        #[serde(default)]
        code: String,
        message: String,
    },
    /// The project's working tree is busy with another turn (started in another window); this one starts after it.
    Waiting,
    Preparing,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ChatRole {
    User,
    Agent,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct UserMessageContent {
    pub text: String,
    pub context: Vec<ContextChip>,
    /// Model and effort the turn ran with; absent on chats saved before it was recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<RunModel>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sent_as: Option<SentAs>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(untagged)]
pub enum ChatMessageContent {
    Agent(Vec<AgentEvent>),
    User(UserMessageContent),
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ChatMessage {
    pub id: String,
    pub chat_id: String,
    pub role: ChatRole,
    pub content: ChatMessageContent,
    pub created_at: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serde_shapes_match_contract() {
        let ev = AgentEvent::PermissionRequest {
            request_id: "r".into(),
            title: "t".into(),
            options: vec![],
            diff: None,
        };
        assert_eq!(
            serde_json::to_string(&ev).unwrap(),
            r#"{"type":"permissionRequest","requestId":"r","title":"t","options":[]}"#
        );
        let a: AgentAction = serde_json::from_str(r#"{"kind":"resolve","threadId":"x"}"#).unwrap();
        assert!(matches!(a, AgentAction::Resolve { thread_id: Some(_), .. }));
        let a: AgentAction = serde_json::from_str(r#"{"kind":"review","ref":"work"}"#).unwrap();
        assert!(matches!(a, AgentAction::Review { .. }));
        let a: AgentAction = serde_json::from_str(r#"{"kind":"chat"}"#).unwrap();
        assert!(matches!(a, AgentAction::Chat));
        let a: AgentAction = serde_json::from_str(r#"{"kind":"thread","threadId":"t"}"#).unwrap();
        assert!(matches!(a, AgentAction::Thread { ref thread_id } if thread_id == "t"));
        let a: AgentAction = serde_json::from_str(r#"{"kind":"reviewFeedback","reviewId":"r"}"#).unwrap();
        assert!(matches!(a, AgentAction::ReviewFeedback { ref review_id } if review_id == "r"));
        assert_eq!(
            serde_json::to_string(&AgentAction::ReviewFeedback { review_id: "r".into() }).unwrap(),
            r#"{"kind":"reviewFeedback","reviewId":"r"}"#
        );
    }
}
