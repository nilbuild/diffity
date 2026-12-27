use std::path::{Component, Path, PathBuf};

use crate::agents::detect::AgentKind;
use crate::agents::types::{AgentAction, AgentMode};

/// The name of the MCP server Diffity starts for each in-app run. Not `diffity`: that is what Settings → Terminal
/// registers in the user's own agent config, and agents load that too, so two servers would share one name.
pub const MCP_SERVER: &str = "diffity_app";

pub const READ_TOOLS: &[&str] = &["get_diff", "list_threads"];
pub const WRITE_TOOLS: &[&str] = &[
    "add_comment",
    "add_general_comment",
    "reply",
    "resolve",
    "dismiss",
    "set_guide",
];

pub const FILE_TOOLS: &[&str] = &["search_code", "list_files"];

pub const TERMINAL_TOOLS: &[&str] = &["set_review_summary", REFRESH_PR, "list_chats", "get_chat"];
pub const REFRESH_PR: &str = "refresh_pr";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionDecision {
    AutoDeny,
    AskUser,
}

pub fn can_write_files(mode: AgentMode) -> bool {
    matches!(mode, AgentMode::Resolve | AgentMode::Edit | AgentMode::Task)
}

/// `kind` is the ACP `ToolKind` in snake_case (`read`, `edit`, `delete`, `move`, `execute`, ...).
pub fn permission_decision(mode: AgentMode, run: RunPermissions, kind: &str) -> PermissionDecision {
    if run == RunPermissions::Untrusted && kind == "execute" {
        return PermissionDecision::AutoDeny;
    }
    if can_write_files(mode) {
        return PermissionDecision::AskUser;
    }
    match kind {
        "edit" | "delete" | "move" | "execute" => PermissionDecision::AutoDeny,
        _ => PermissionDecision::AskUser,
    }
}

/// Settings key for Settings → Claude Code → Permissions.
pub const PERMISSIONS_SETTING: &str = "agent.permissions";

/// What the user chose for runs that may edit files.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PermissionSetting {
    /// Run in the adapter's bypass mode: no prompts at all.
    #[default]
    Skip,
    /// The first allowed edit covers every later edit in the same run.
    AskOnce,
    /// Prompt for every edit.
    AskEach,
}

impl PermissionSetting {
    pub fn parse(value: Option<&str>) -> Self {
        match value.map(str::trim) {
            Some("askOnce") => Self::AskOnce,
            Some("askEach") => Self::AskEach,
            _ => Self::Skip,
        }
    }
}

/// How one turn handles permission requests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunPermissions {
    /// Review / ask: file mutations and shell commands are denied without asking; everything else asks.
    ReadOnly,
    /// Review / ask under "Skip all permission prompts": mutations are still denied, but reading,
    /// searching and fetching go through without asking.
    ReadOnlyQuiet,
    /// No prompts; the adapter runs in `bypassPermissions` when it offers it.
    Bypass,
    /// Ask for the first edit; allowing it approves the rest of the run's edits. Shell commands still ask.
    AskOnce,
    /// Ask for every edit and command.
    AskEach,
    /// A task run: edits inside the task's worktree go through without asking; anything else (shell
    /// commands, edits outside the folder) asks.
    Worktree,
    Untrusted,
}

impl RunPermissions {
    /// What "Don't ask again" turns this run into: no prompts for anything the run may do.
    pub fn skipping_prompts_if(self, skip: bool) -> Self {
        match (self, skip) {
            (_, false) => self,
            (Self::Untrusted, true) => Self::Untrusted,
            (Self::ReadOnly | Self::ReadOnlyQuiet, true) => Self::ReadOnlyQuiet,
            (_, true) => Self::Bypass,
        }
    }

    pub fn confined_if(self, untrusted: bool) -> Self {
        match (self, untrusted) {
            (_, false) | (Self::ReadOnly | Self::ReadOnlyQuiet, true) => self,
            (_, true) => Self::Untrusted,
        }
    }

    /// The ACP session mode (`session/set_mode`) this turn should run in. Codex starts in its "Auto
    /// review" mode, which edits without asking, so every prompting run moves it to `read-only`, where
    /// edits and commands come to Diffity as permission requests. OpenCode's modes are its agents: every
    /// run uses `build`, the one Diffity's launch config makes ask (`detect::OPENCODE_CONFIG`), since a
    /// project can make another agent the default.
    pub fn acp_mode_id(self, agent: AgentKind) -> &'static str {
        match (agent, self) {
            (AgentKind::Codex, Self::Bypass) => "agent-full-access",
            (AgentKind::Codex, _) => "read-only",
            (AgentKind::OpenCode, _) => "build",
            (AgentKind::Antigravity, _) => "default",
            (_, Self::Bypass) => "bypassPermissions",
            _ => "default",
        }
    }
}

/// Whether a run must stop when the agent can't be put in its `acp_mode_id`. OpenCode's other agents
/// (and any a project defines) skip the permissions Diffity's launch config sets on `build`, so
/// prompting there could edit files in a review.
pub fn mode_required(agent: AgentKind, run: RunPermissions) -> bool {
    match agent {
        AgentKind::OpenCode | AgentKind::Antigravity => true,
        AgentKind::Claude => run != RunPermissions::Bypass,
        _ => run == RunPermissions::Untrusted,
    }
}

/// Actions that are expected to change code. Read-style actions never get bypass, even in a writable chat.
pub fn action_edits(action: &AgentAction) -> bool {
    matches!(
        action,
        AgentAction::Chat
            | AgentAction::Resolve { .. }
            | AgentAction::Thread { .. }
            | AgentAction::ReviewFeedback { .. }
    )
}

pub fn run_permissions(
    mode: AgentMode,
    action: &AgentAction,
    setting: PermissionSetting,
) -> RunPermissions {
    if !can_write_files(mode) {
        return RunPermissions::ReadOnly.skipping_prompts_if(setting == PermissionSetting::Skip);
    }
    if !action_edits(action) {
        return RunPermissions::AskEach;
    }
    if mode == AgentMode::Task && setting != PermissionSetting::Skip {
        return RunPermissions::Worktree;
    }
    match setting {
        PermissionSetting::Skip => RunPermissions::Bypass,
        PermissionSetting::AskOnce => RunPermissions::AskOnce,
        PermissionSetting::AskEach => RunPermissions::AskEach,
    }
}

/// Whether a request of this ACP tool kind is an edit (the kind "Allow for this run" covers).
pub fn is_edit_kind(kind: &str) -> bool {
    matches!(kind, "edit" | "delete" | "move")
}

/// ACP tool kinds that only look at things, never change them.
fn is_read_kind(kind: &str) -> bool {
    matches!(kind, "read" | "search" | "fetch" | "think")
}

/// Requests answered without showing the user anything, given the run and whether edits were already approved.
pub fn auto_allow(run: RunPermissions, kind: &str, is_edit: bool, run_approved: bool) -> bool {
    match run {
        RunPermissions::Bypass => true,
        RunPermissions::ReadOnly => false,
        RunPermissions::ReadOnlyQuiet => !is_edit && is_read_kind(kind),
        RunPermissions::AskOnce | RunPermissions::AskEach | RunPermissions::Worktree => is_edit && run_approved,
        RunPermissions::Untrusted => (!is_edit && is_read_kind(kind)) || (is_edit && run_approved),
    }
}

/// `a/./b/../c` → `a/c`, without touching the disk (the file may not exist yet).
fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

/// Where `path` really points: its deepest part that exists has its symlinks resolved, the rest (files not written
/// yet) is appended as is. None when a part that exists can't be resolved, such as a dangling symlink.
fn resolved(path: &Path) -> Option<PathBuf> {
    let mut existing = normalize(path);
    let mut rest = Vec::new();
    while existing.symlink_metadata().is_err() {
        rest.push(existing.file_name()?.to_owned());
        if !existing.pop() {
            return None;
        }
    }
    let mut out = existing.canonicalize().ok()?;
    for part in rest.into_iter().rev() {
        out.push(part);
    }
    Some(out)
}

/// Parts of a folder that change what git runs or where it writes: edits there always ask.
const GUARDED: &[&str] = &[".git", ".husky", ".githooks"];

/// A task run's edit goes through without asking when every path it writes is really inside the task's folder,
/// after following symlinks, and not in its git or hook files.
pub fn worktree_allows(run: RunPermissions, is_edit: bool, paths: &[PathBuf], root: &Path) -> bool {
    if !matches!(run, RunPermissions::Worktree | RunPermissions::Untrusted) || !is_edit || paths.is_empty() {
        return false;
    }
    let Some(root) = resolved(root) else {
        return false;
    };
    paths.iter().all(|path| {
        let Some(real) = resolved(path) else {
            return false;
        };
        let Ok(inside) = real.strip_prefix(&root) else {
            return false;
        };
        !inside.components().any(|part| GUARDED.iter().any(|guarded| part.as_os_str() == *guarded))
    })
}

/// Whether allowing this request approves the remaining edits of the run.
pub fn approves_run(run: RunPermissions, is_edit: bool, for_run: bool) -> bool {
    if !is_edit {
        return false;
    }
    for_run || run == RunPermissions::AskOnce
}

pub fn is_diffity_tool(tool: &str) -> bool {
    READ_TOOLS.iter().chain(WRITE_TOOLS).chain(FILE_TOOLS).any(|t| *t == tool)
}

pub fn all_inside(paths: &[PathBuf], roots: &[PathBuf]) -> bool {
    let roots: Vec<PathBuf> = roots.iter().filter_map(|root| resolved(root)).collect();
    !paths.is_empty()
        && paths.iter().all(|path| resolved(path).is_some_and(|real| roots.iter().any(|root| real.starts_with(root))))
}

pub fn allowed_tools(mode: AgentMode) -> Vec<&'static str> {
    let mut tools = READ_TOOLS.to_vec();
    if mode != AgentMode::Ask {
        tools.extend_from_slice(WRITE_TOOLS);
    }
    tools
}

pub fn tool_allowed(mode: AgentMode, tool: &str) -> bool {
    allowed_tools(mode).contains(&tool)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_only_modes_deny_mutations() {
        for mode in [AgentMode::Ask, AgentMode::Review] {
            assert!(!can_write_files(mode));
            for kind in ["edit", "delete", "move", "execute"] {
                assert_eq!(
                    permission_decision(mode, RunPermissions::ReadOnly, kind),
                    PermissionDecision::AutoDeny,
                    "{mode:?} {kind}"
                );
            }
            for kind in ["read", "search", "fetch", "think", "other"] {
                assert_eq!(
                    permission_decision(mode, RunPermissions::ReadOnly, kind),
                    PermissionDecision::AskUser,
                    "{mode:?} {kind}"
                );
            }
        }
    }

    #[test]
    fn write_modes_forward_everything() {
        for mode in [AgentMode::Resolve, AgentMode::Edit] {
            assert!(can_write_files(mode));
            for kind in ["edit", "delete", "execute", "read", "other"] {
                assert_eq!(permission_decision(mode, RunPermissions::AskEach, kind), PermissionDecision::AskUser);
            }
        }
    }

    fn resolve() -> AgentAction {
        AgentAction::Resolve {
            thread_id: None,
            thread_ids: vec![],
            note: None,
        }
    }

    #[test]
    fn parses_permission_setting() {
        assert_eq!(PermissionSetting::parse(None), PermissionSetting::Skip);
        assert_eq!(PermissionSetting::parse(Some("")), PermissionSetting::Skip);
        assert_eq!(PermissionSetting::parse(Some("askOnce")), PermissionSetting::AskOnce);
        assert_eq!(PermissionSetting::parse(Some("askEach")), PermissionSetting::AskEach);
        assert_eq!(PermissionSetting::parse(Some("bogus")), PermissionSetting::Skip);
    }

    #[test]
    fn editing_actions_follow_the_setting() {
        let editing = [
            resolve(),
            AgentAction::Thread {
                thread_id: "t".into(),
            },
            AgentAction::ReviewFeedback {
                review_id: "r".into(),
            },
            AgentAction::Chat,
        ];
        for mode in [AgentMode::Resolve, AgentMode::Edit] {
            for action in &editing {
                assert_eq!(
                    run_permissions(mode, action, PermissionSetting::Skip),
                    RunPermissions::Bypass,
                    "{mode:?} {action:?}"
                );
                assert_eq!(
                    run_permissions(mode, action, PermissionSetting::AskOnce),
                    RunPermissions::AskOnce
                );
                assert_eq!(
                    run_permissions(mode, action, PermissionSetting::AskEach),
                    RunPermissions::AskEach
                );
            }
        }
        assert_eq!(RunPermissions::Bypass.acp_mode_id(AgentKind::Claude), "bypassPermissions");
        assert_eq!(RunPermissions::AskOnce.acp_mode_id(AgentKind::Claude), "default");
        assert_eq!(RunPermissions::Bypass.acp_mode_id(AgentKind::Codex), "agent-full-access");
        assert_eq!(RunPermissions::AskEach.acp_mode_id(AgentKind::Codex), "read-only");
        assert_eq!(RunPermissions::ReadOnly.acp_mode_id(AgentKind::Codex), "read-only");
        for run in [RunPermissions::Bypass, RunPermissions::AskEach, RunPermissions::ReadOnly] {
            assert_eq!(run.acp_mode_id(AgentKind::OpenCode), "build");
            assert_eq!(run.acp_mode_id(AgentKind::Antigravity), "default");
            assert!(mode_required(AgentKind::Antigravity, run));
        }
    }

    #[test]
    fn review_and_ask_never_bypass() {
        let review = AgentAction::Review {
            r#ref: "work".into(),
            focus: None,
            instructions: None,
            paths: vec![],
        };
        for mode in [AgentMode::Ask, AgentMode::Review] {
            for action in [review.clone(), resolve(), AgentAction::Chat] {
                let run = run_permissions(mode, &action, PermissionSetting::Skip);
                assert_eq!(run, RunPermissions::ReadOnlyQuiet, "{mode:?} {action:?}");
                assert_eq!(run.acp_mode_id(AgentKind::Claude), "default");
                assert_eq!(
                    run_permissions(mode, &action, PermissionSetting::AskEach),
                    RunPermissions::ReadOnly
                );
            }
        }
        let explain = AgentAction::Explain { path: "a.rs".into() };
        assert_eq!(
            run_permissions(AgentMode::Resolve, &explain, PermissionSetting::Skip),
            RunPermissions::AskEach
        );
        assert_eq!(
            run_permissions(AgentMode::Edit, &review, PermissionSetting::Skip),
            RunPermissions::AskEach
        );
    }

    #[test]
    fn dont_ask_again_never_unlocks_writes_in_read_only_runs() {
        assert_eq!(RunPermissions::ReadOnly.skipping_prompts_if(true), RunPermissions::ReadOnlyQuiet);
        assert_eq!(RunPermissions::AskOnce.skipping_prompts_if(true), RunPermissions::Bypass);
        assert_eq!(RunPermissions::AskEach.skipping_prompts_if(false), RunPermissions::AskEach);
    }

    #[test]
    fn auto_allow_rules() {
        assert!(auto_allow(RunPermissions::Bypass, "execute", false, false));
        assert!(auto_allow(RunPermissions::Bypass, "edit", true, false));
        assert!(!auto_allow(RunPermissions::ReadOnly, "edit", true, true));
        assert!(!auto_allow(RunPermissions::ReadOnly, "fetch", false, false));
        assert!(auto_allow(RunPermissions::ReadOnlyQuiet, "fetch", false, false));
        assert!(auto_allow(RunPermissions::ReadOnlyQuiet, "read", false, false));
        assert!(!auto_allow(RunPermissions::ReadOnlyQuiet, "other", false, false), "unknown tools keep asking");
        assert!(!auto_allow(RunPermissions::ReadOnlyQuiet, "edit", true, true));
        assert!(!auto_allow(RunPermissions::AskOnce, "edit", true, false));
        assert!(auto_allow(RunPermissions::AskOnce, "edit", true, true));
        assert!(!auto_allow(RunPermissions::AskOnce, "execute", false, true), "shell keeps asking");
        assert!(auto_allow(RunPermissions::AskEach, "edit", true, true));
        assert!(!auto_allow(RunPermissions::AskEach, "execute", false, true));
    }

    #[test]
    fn worktree_edits_stay_inside_after_symlinks() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("task");
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::create_dir_all(tmp.path().join("other")).unwrap();
        std::os::unix::fs::symlink(tmp.path().join("other"), root.join("shared")).unwrap();
        let run = RunPermissions::Worktree;
        assert!(worktree_allows(run, true, &[root.join("src/new.ts")], &root), "new files inside are fine");
        assert!(!worktree_allows(run, true, &[root.join("shared/x.ts")], &root), "a symlink out of the folder asks");
        assert!(!worktree_allows(run, true, &[root.join(".git")], &root), "the worktree's git link asks");
        assert!(!worktree_allows(run, true, &[root.join(".husky/pre-commit")], &root), "hooks ask");
    }

    #[test]
    fn run_approval_rules() {
        assert!(approves_run(RunPermissions::AskOnce, true, false));
        assert!(!approves_run(RunPermissions::AskEach, true, false));
        assert!(approves_run(RunPermissions::AskEach, true, true));
        assert!(!approves_run(RunPermissions::AskOnce, false, true), "commands never approve the run");
    }

    #[test]
    fn ask_mode_exposes_only_read_tools() {
        assert_eq!(
            allowed_tools(AgentMode::Ask),
            vec!["get_diff", "list_threads"]
        );
        assert!(!tool_allowed(AgentMode::Ask, "add_comment"));
        assert!(tool_allowed(AgentMode::Review, "add_comment"));
        assert!(tool_allowed(AgentMode::Resolve, "resolve"));
        assert!(tool_allowed(AgentMode::Edit, "dismiss"));
        assert!(!tool_allowed(AgentMode::Review, "rm_rf"));
    }

    #[test]
    fn task_runs_allow_edits_only_inside_the_worktree() {
        let chat = AgentAction::Chat;
        assert_eq!(run_permissions(AgentMode::Task, &chat, PermissionSetting::AskEach), RunPermissions::Worktree);
        assert_eq!(run_permissions(AgentMode::Task, &chat, PermissionSetting::AskOnce), RunPermissions::Worktree);
        assert_eq!(run_permissions(AgentMode::Task, &chat, PermissionSetting::Skip), RunPermissions::Bypass);
        let root = Path::new("/w/demo/task");
        let run = RunPermissions::Worktree;
        assert!(worktree_allows(run, true, &[PathBuf::from("/w/demo/task/src/a.ts")], root));
        assert!(!worktree_allows(run, true, &[PathBuf::from("/w/demo/task/../other/a.ts")], root));
        assert!(!worktree_allows(run, true, &[PathBuf::from("/etc/hosts")], root));
        assert!(!worktree_allows(run, false, &[PathBuf::from("/w/demo/task/a")], root), "commands still ask");
        assert!(!worktree_allows(run, true, &[], root), "an edit with no known path asks");
        assert!(!worktree_allows(RunPermissions::AskEach, true, &[PathBuf::from("/w/demo/task/a")], root));
        assert_eq!(run.skipping_prompts_if(true), RunPermissions::Bypass);
    }

    #[test]
    fn claude_never_runs_in_a_mode_that_skips_prompts() {
        for run in [
            RunPermissions::ReadOnly,
            RunPermissions::ReadOnlyQuiet,
            RunPermissions::AskOnce,
            RunPermissions::AskEach,
            RunPermissions::Worktree,
            RunPermissions::Untrusted,
        ] {
            assert!(mode_required(AgentKind::Claude, run), "{run:?}");
        }
        assert!(!mode_required(AgentKind::Claude, RunPermissions::Bypass));
    }

    #[test]
    fn fork_checkouts_never_run_commands() {
        let chat = AgentAction::Chat;
        for mode in [AgentMode::Task, AgentMode::Edit, AgentMode::Resolve] {
            for setting in [PermissionSetting::Skip, PermissionSetting::AskOnce, PermissionSetting::AskEach] {
                let run = run_permissions(mode, &chat, setting).confined_if(true);
                assert_eq!(run, RunPermissions::Untrusted, "{mode:?} {setting:?}");
                assert_eq!(run.skipping_prompts_if(true), RunPermissions::Untrusted);
                assert_ne!(run.acp_mode_id(AgentKind::Claude), "bypassPermissions");
                assert_eq!(permission_decision(mode, run, "execute"), PermissionDecision::AutoDeny);
                assert_eq!(permission_decision(mode, run, "edit"), PermissionDecision::AskUser);
                assert!(!auto_allow(run, "execute", false, true));
                assert!(mode_required(AgentKind::Claude, run));
            }
        }
        let run = RunPermissions::Untrusted;
        assert!(auto_allow(run, "read", false, false));
        let root = Path::new("/w/demo/pr");
        assert!(worktree_allows(run, true, &[PathBuf::from("/w/demo/pr/src/a.ts")], root));
        assert!(!worktree_allows(run, true, &[PathBuf::from("/etc/hosts")], root));
        assert!(!worktree_allows(run, true, &[PathBuf::from("/w/demo/pr/.husky/pre-commit")], root));
        assert_eq!(RunPermissions::ReadOnlyQuiet.confined_if(true), RunPermissions::ReadOnlyQuiet);
        assert_eq!(RunPermissions::Bypass.confined_if(false), RunPermissions::Bypass);
    }

    #[cfg(unix)]
    #[test]
    fn reads_stay_inside_the_project_through_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        std::fs::write(repo.join("a.txt"), "a").unwrap();
        std::fs::write(dir.path().join("secret"), "s").unwrap();
        std::os::unix::fs::symlink(dir.path().join("secret"), repo.join("link")).unwrap();
        let roots = [repo.clone()];
        assert!(all_inside(&[repo.join("a.txt")], &roots));
        assert!(!all_inside(&[repo.join("link")], &roots));
        assert!(!all_inside(&[repo.join("a.txt"), dir.path().join("secret")], &roots));
        assert!(!all_inside(&[repo.join("../secret")], &roots));
        assert!(!all_inside(&[], &roots));
    }
}
