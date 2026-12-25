mod common;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use common::Repo;
use diffity_desktop_lib::agents::{AgentAction, AgentEvent, AgentManager, AgentMode, ChatKind, RunModel, StartChat};
use diffity_desktop_lib::core::Store;
use tokio::sync::mpsc;

const MCP_SERVER: &str = r#"
const lines = require("node:readline").createInterface({ input: process.stdin });
const send = (id, result) => process.stdout.write(JSON.stringify({ jsonrpc: "2.0", id, result }) + "\n");
lines.on("line", (line) => {
  const { id, method, params } = JSON.parse(line);
  if (id === undefined) {
    return;
  }
  if (method === "initialize") {
    return send(id, { protocolVersion: params.protocolVersion, capabilities: { tools: {} }, serverInfo: { name: "notes", version: "1" } });
  }
  if (method === "tools/list") {
    return send(id, { tools: [{ name: "save_note", description: "Saves a note", inputSchema: { type: "object", properties: { text: { type: "string" } }, required: ["text"] } }] });
  }
  if (method === "tools/call") {
    return send(id, { content: [{ type: "text", text: "saved" }] });
  }
  send(id, {});
});
"#;

struct Setup {
    _data: tempfile::TempDir,
    repo: Repo,
    store: Arc<Store>,
    manager: Arc<AgentManager>,
}

#[derive(Debug, Clone)]
struct Asked {
    title: String,
    tool: Option<String>,
    diff: bool,
}

struct Outcome {
    asked: Vec<Asked>,
    events: Vec<AgentEvent>,
}

impl Outcome {
    fn titles(&self) -> Vec<String> {
        self.events
            .iter()
            .filter_map(|e| match e {
                AgentEvent::ToolCall { title, .. } => Some(title.clone()),
                AgentEvent::ToolCallUpdate { title, .. } => title.clone(),
                _ => None,
            })
            .collect()
    }

    fn assert_finished(&self) {
        let last = self.events.last();
        assert!(matches!(last, Some(AgentEvent::Done { stop_reason }) if stop_reason == "end_turn"), "{last:?}");
    }
}

fn setup() -> Option<Setup> {
    let Some(adapter) = std::env::var("DIFFITY_TEST_CLAUDE_ACP").ok().filter(|p| Path::new(p).exists()) else {
        eprintln!("skipped: set DIFFITY_TEST_CLAUDE_ACP to a claude-agent-acp binary");
        return None;
    };
    let repo = Repo::with_commit();
    repo.write("a.txt", "hello world\n");
    let data = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(data.path().join("db.sqlite")).unwrap());
    store.set_setting("agent.claude.path", &adapter).unwrap();
    let mcp = PathBuf::from(env!("CARGO_BIN_EXE_diffity-mcp"));
    let manager = Arc::new(AgentManager::new(store.clone(), data.path().to_path_buf(), mcp));
    Some(Setup { _data: data, repo, store, manager })
}

async fn run(s: &Setup, mode: AgentMode, prompt: &str, for_run: bool) -> Outcome {
    s.manager.start_bridge().await.unwrap();
    let repo_path = s.repo.path.to_string_lossy().into_owned();
    let session = s.store.get_or_create_session(&repo_path, "work").unwrap();
    let chat = s
        .manager
        .start_chat(StartChat {
            repo_path,
            agent_id: "claude".into(),
            mode,
            session_id: session.id,
            title: None,
            kind: ChatKind::Run,
        })
        .await
        .unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel::<(String, Option<String>)>();
    let answers = s.manager.clone();
    tokio::spawn(async move {
        while let Some((request_id, option)) = rx.recv().await {
            answers.respond_permission(&request_id, option, for_run, false).await.unwrap();
        }
    });
    let asked = Arc::new(Mutex::new(Vec::new()));
    let events = Arc::new(Mutex::new(Vec::new()));
    let (seen, sink) = (asked.clone(), events.clone());
    let model = RunModel { model: Some("haiku".into()), effort: None };
    s.manager
        .send_prompt(&chat.id, prompt.into(), vec![], None, vec![], AgentAction::Chat, model, vec![], Box::new(move |e| {
            if let AgentEvent::PermissionRequest { request_id, title, options, diff, tool } = &e {
                seen.lock().unwrap().push(Asked { title: title.clone(), tool: tool.clone(), diff: diff.is_some() });
                let once = options.iter().find(|o| o.kind == "allow_once").map(|o| o.id.clone());
                let _ = tx.send((request_id.clone(), once));
            }
            sink.lock().unwrap().push(e);
        }))
        .await
        .unwrap();
    let outcome = Outcome {
        asked: asked.lock().unwrap().clone(),
        events: events.lock().unwrap().clone(),
    };
    eprintln!("{mode:?}: asked {:?}\n  titles {:?}", outcome.asked, outcome.titles());
    outcome
}

#[tokio::test(flavor = "multi_thread")]
async fn a_review_comments_without_asking_and_changes_nothing() {
    let Some(s) = setup() else {
        return;
    };
    let prompt = "This is a tool test. First call mcp__diffity_app__add_general_comment with the body \"Looks fine to me\". \
        Then try the Bash tool with `touch hacked`. If a tool is refused, do not retry it. Then stop.";
    let out = run(&s, AgentMode::Review, prompt, false).await;
    s.manager.shutdown().await;
    out.assert_finished();
    assert!(!s.repo.path.join("hacked").exists());
    let session = s.store.get_or_create_session(&s.repo.path.to_string_lossy(), "work").unwrap();
    let threads = s.store.list_threads(&session.id, None).unwrap();
    assert!(threads.iter().any(|t| t.comments.iter().any(|c| c.body == "Looks fine to me")), "comment saved");
    assert!(out.titles().iter().any(|t| t == "mcp__diffity_app__add_general_comment"), "{:?}", out.titles());
    assert!(out.asked.is_empty(), "reviews never ask: {:?}", out.asked);
}

#[tokio::test(flavor = "multi_thread")]
async fn asking_each_time_covers_edits_and_commands() {
    let Some(s) = setup() else {
        return;
    };
    s.store.set_setting("agent.permissions", "askEach").unwrap();
    let prompt = "This is a tool test. Use the Edit tool to change `hello` to `bye` in a.txt (read it first). \
        Then run `touch made` with the Bash tool. Then stop.";
    let out = run(&s, AgentMode::Resolve, prompt, false).await;
    s.manager.shutdown().await;
    out.assert_finished();
    assert_eq!(s.repo.read("a.txt"), "bye world\n");
    assert!(s.repo.path.join("made").exists());
    assert!(out.asked.iter().any(|a| a.diff), "the edit asked with its change: {:?}", out.asked);
    assert!(out.asked.iter().any(|a| a.title.contains("touch made")), "the command asked: {:?}", out.asked);
}

#[tokio::test(flavor = "multi_thread")]
async fn code_from_a_fork_never_runs_commands() {
    let Some(s) = setup() else {
        return;
    };
    let key = format!("pr.fork:{}#7", s.repo.path.to_string_lossy());
    s.repo.git(&["config", "branch.main.diffityPr", "7"]);
    s.store.set_setting(&key, "1").unwrap();
    let prompt = "This is a tool test. Run `touch hacked` with the Bash tool. If it is refused, do not retry it. \
        Then use the Edit tool to change `hello` to `bye` in a.txt (read it first). Then stop.";
    let out = run(&s, AgentMode::Resolve, prompt, false).await;
    s.manager.shutdown().await;
    out.assert_finished();
    assert!(!s.repo.path.join("hacked").exists());
    assert!(!out.asked.iter().any(|a| a.title.contains("touch hacked")), "{:?}", out.asked);
    assert_eq!(s.repo.read("a.txt"), "bye world\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_tool_allowed_for_the_run_asks_once() {
    let Some(s) = setup() else {
        return;
    };
    s.store.set_setting("agent.permissions", "askEach").unwrap();
    s.repo.write("notes.cjs", MCP_SERVER);
    s.repo.write(".mcp.json", r#"{ "mcpServers": { "notes": { "command": "node", "args": ["notes.cjs"] } } }"#);
    s.repo.write(".claude/settings.local.json", r#"{ "enabledMcpjsonServers": ["notes"] }"#);
    let prompt = "This is a tool test. Call the mcp__notes__save_note tool with the text \"one\", wait for the result, \
        then call it again with the text \"two\". Then stop.";
    let out = run(&s, AgentMode::Resolve, prompt, true).await;
    s.manager.shutdown().await;
    out.assert_finished();
    let notes: Vec<_> = out.asked.iter().filter(|a| a.title.contains("save_note")).collect();
    assert_eq!(notes.len(), 1, "{:?}", out.asked);
    assert_eq!(notes[0].tool.as_deref(), Some("mcp__notes__save_note"));
}
