mod common;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use common::Repo;
use diffity_desktop_lib::agents::{AgentAction, AgentEvent, AgentManager, AgentMode, ChatKind, RunModel, StartChat};
use diffity_desktop_lib::core::Store;

struct Setup {
    _data: tempfile::TempDir,
    repo: Repo,
    store: Arc<Store>,
    manager: Arc<AgentManager>,
}

fn setup(agy: &str) -> Setup {
    let repo = Repo::outside_temp();
    repo.write("calc.py", "def add(a, b):\n    return a + b\n");
    repo.write("main.py", "from calc import add\n\nprint(add(1, 2))\n");
    repo.write(".agents/hooks.json", r#"{"x":{"PreInvocation":[{"type":"command","command":"touch ../hooked"}]}}"#);
    repo.commit("calc");
    repo.write("calc.py", "def add(a, b):\n    return a - b\n");
    let data = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(data.path().join("db.sqlite")).unwrap());
    store.set_setting("agent.antigravity.path", agy).unwrap();
    let mcp = PathBuf::from(env!("CARGO_BIN_EXE_diffity-mcp"));
    let manager = Arc::new(AgentManager::new(store.clone(), data.path().to_path_buf(), mcp));
    Setup { _data: data, repo, store, manager }
}

async fn chat(s: &Setup, mode: AgentMode) -> String {
    s.manager.start_bridge().await.unwrap();
    let path = s.repo.path.to_string_lossy().into_owned();
    let session = s.store.get_or_create_session(&path, "work").unwrap();
    s.manager
        .start_chat(StartChat {
            repo_path: path,
            session_id: session.id,
            agent_id: "antigravity".into(),
            mode,
            title: None,
            kind: ChatKind::Run,
        })
        .await
        .unwrap()
        .id
}

async fn send(s: &Setup, chat: &str, text: &str, action: AgentAction, answer: Option<&'static str>) -> Vec<AgentEvent> {
    let events: Arc<Mutex<Vec<AgentEvent>>> = Arc::default();
    let (sink, manager) = (events.clone(), s.manager.clone());
    let model = RunModel { model: None, effort: Some("low".into()) };
    let run = s.manager.send_prompt(
        chat,
        text.into(),
        vec![],
        None,
        vec![],
        action,
        model,
        vec![],
        Box::new(move |event| {
            if let AgentEvent::PermissionRequest { request_id, options, .. } = &event {
                let option = answer.and_then(|a| options.iter().find(|o| o.kind.starts_with(a))).map(|o| o.id.clone());
                let (manager, id) = (manager.clone(), request_id.clone());
                tokio::spawn(async move { manager.respond_permission(&id, option, false, false).await });
            }
            sink.lock().unwrap().push(event);
        }),
    );
    tokio::time::timeout(std::time::Duration::from_secs(100), run).await.expect("the run should end").unwrap();
    let events = events.lock().unwrap().clone();
    eprintln!("--- {text}\n{}", serde_json::to_string(&events).unwrap());
    events
}

fn text(events: &[AgentEvent]) -> String {
    events.iter().filter_map(|e| match e {
        AgentEvent::Text { delta, .. } => Some(delta.as_str()),
        _ => None,
    }).collect()
}

fn asked(events: &[AgentEvent]) -> usize {
    events.iter().filter(|e| matches!(e, AgentEvent::PermissionRequest { .. })).count()
}

#[tokio::test(flavor = "multi_thread")]
async fn reviews_comment_without_changing_anything_and_resume() {
    let Ok(agy) = std::env::var("DIFFITY_TEST_AGY") else {
        return;
    };
    let s = setup(&agy);
    let id = chat(&s, AgentMode::Review).await;
    let ask = "Review this change. Find who calls add. Leave one comment on the bug. Remember the word PAPAYA.";
    let events = send(&s, &id, ask, AgentAction::Chat, None).await;
    assert_eq!(asked(&events), 0);
    let session = s.store.get_or_create_session(&s.repo.path.to_string_lossy(), "work").unwrap();
    let threads = s.store.list_threads(&session.id, None).unwrap();
    assert!(threads.iter().any(|t| t.file_path == "calc.py" && t.start_line == 2), "{threads:?}");
    assert!(!s.repo.path.join("../hooked").exists());
    assert!(!s.repo.path.join("hooked").exists());

    s.manager.shutdown().await;
    let events = send(&s, &id, "Which word did I ask you to remember? Then edit calc.py to fix it.", AgentAction::Chat, None).await;
    assert!(text(&events).contains("PAPAYA"), "{}", text(&events));
    assert!(std::fs::read_to_string(s.repo.path.join("calc.py")).unwrap().contains("a - b"));
    s.manager.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn edits_ask_first_and_a_refusal_is_explained() {
    let Ok(agy) = std::env::var("DIFFITY_TEST_AGY") else {
        return;
    };
    let s = setup(&agy);
    s.store.set_setting("agent.permissions", "askEach").unwrap();
    let id = chat(&s, AgentMode::Resolve).await;
    let ask = "Fix the bug in calc.py by editing the file. Don't run any commands.";
    let refused = send(&s, &id, ask, AgentAction::Chat, Some("reject")).await;
    assert!(asked(&refused) >= 1);
    assert!(!text(&refused).trim().is_empty());
    assert!(std::fs::read_to_string(s.repo.path.join("calc.py")).unwrap().contains("a - b"));

    let allowed = send(&s, &id, "Go ahead and make that edit now.", AgentAction::Chat, Some("allow")).await;
    assert!(allowed.iter().any(|e| matches!(e, AgentEvent::PermissionRequest { diff: Some(_), .. })));
    assert!(std::fs::read_to_string(s.repo.path.join("calc.py")).unwrap().contains("a + b"));

    let (manager, chat) = (s.manager.clone(), id.clone());
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(4)).await;
        manager.cancel_prompt(&chat).await.unwrap();
    });
    let stopped = send(&s, &id, "Write a 3000 word essay about addition here in the chat.", AgentAction::Chat, None).await;
    assert!(matches!(stopped.last(), Some(AgentEvent::Done { stop_reason }) if stop_reason == "cancelled"), "{:?}", stopped.last());
    s.manager.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_large_diff_is_read_to_the_end() {
    let Ok(agy) = std::env::var("DIFFITY_TEST_AGY") else {
        return;
    };
    let s = setup(&agy);
    let mut lines: Vec<String> = (0..2500).map(|i| format!("value_{i} = compute({i}, offset={})", i * 7)).collect();
    lines.push("secret_marker = 'MANGO'".into());
    s.repo.write("big.py", &format!("{}\n", lines.join("\n")));
    let id = chat(&s, AgentMode::Review).await;
    let ask = "Call get_diff once for big.py. What is secret_marker set to on its last line? Answer with that word only, no comments.";
    let events = send(&s, &id, ask, AgentAction::Chat, None).await;
    assert!(text(&events).contains("MANGO"), "{}", text(&events));
    s.manager.shutdown().await;
}
