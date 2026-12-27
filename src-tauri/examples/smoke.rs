//! Live smoke test against an installed agent. Costs tokens.
//! `cargo build --features mcp --bin diffity-mcp && cargo run --example smoke -- <claude|codex|opencode|gemini> [repo] [review|ask|edit|thread]`
//! `resolve` leaves a plain comment asking for a fix and runs `resolve` on it; `SMOKE_PERMISSIONS=askOnce|askEach` overrides the default (skip); `SMOKE_MODEL` picks the model.
//! `guide` writes a reading guide for `SMOKE_REF` (default `work`) and prints it; `SMOKE_TIMEOUT` (seconds) gives it longer.
//! `SMOKE_LINKED` (comma-separated absolute paths) passes other projects the agent may read.
//! `thread` leaves a user comment mentioning the agent (`@claude`, `@codex`, `@opencode`) on math.js and runs the `thread` action (auto-approves writes).

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use diffity_desktop_lib::agents::{AgentAction, AgentEvent, AgentManager, AgentMode, ChatKind, StartChat};
use diffity_desktop_lib::core::Store;

fn git(repo: &Path, args: &[&str]) -> anyhow::Result<()> {
    let status = Command::new("git")
        .args([
            "-c",
            "user.name=smoke",
            "-c",
            "user.email=smoke@example.com",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .current_dir(repo)
        .status()?;
    anyhow::ensure!(status.success(), "git {args:?} failed");
    Ok(())
}

fn make_repo(dir: &Path) -> anyhow::Result<PathBuf> {
    git(dir, &["init", "-q"])?;
    std::fs::write(dir.join("math.js"), "export function average(xs) {\n  let sum = 0;\n  for (const x of xs) sum += x;\n  return sum / xs.length;\n}\n")?;
    git(dir, &["add", "."])?;
    git(dir, &["commit", "-q", "-m", "init"])?;
    std::fs::write(
        dir.join("math.js"),
        "export function average(xs) {\n  let sum = 0;\n  for (let i = 0; i <= xs.length; i++) sum += xs[i];\n  return sum / xs.length;\n}\n",
    )?;
    Ok(dir.canonicalize()?)
}

fn mcp_binary() -> PathBuf {
    if let Ok(p) = std::env::var("DIFFITY_MCP_BIN") {
        return PathBuf::from(p);
    }
    std::env::current_exe()
        .ok()
        .and_then(|p| {
            p.parent()
                .and_then(|d| d.parent())
                .map(|d| d.join("diffity-mcp"))
        })
        .unwrap_or_else(|| PathBuf::from("diffity-mcp"))
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .try_init();
    let mut args = std::env::args().skip(1);
    let agent = args.next().unwrap_or_else(|| "claude".into());
    let tmp = tempfile::tempdir()?;
    let repo = match args.next().filter(|a| a != "-") {
        Some(r) => PathBuf::from(r).canonicalize()?,
        None => make_repo(tmp.path())?,
    };
    let mode_arg = args.next();
    let thread_mode = mode_arg.as_deref() == Some("thread");
    let resolve_mode = mode_arg.as_deref() == Some("resolve");
    let guide_mode = mode_arg.as_deref() == Some("guide");
    let session_ref = std::env::var("SMOKE_REF").unwrap_or_else(|_| "work".into());
    let mode = match mode_arg.as_deref() {
        Some("ask") => AgentMode::Ask,
        Some("edit") => AgentMode::Edit,
        Some("thread") | Some("resolve") => AgentMode::Resolve,
        _ => AgentMode::Review,
    };
    let repo_path = repo.to_string_lossy().into_owned();

    let data = tempfile::Builder::new()
        .prefix("dsmoke")
        .tempdir_in("/tmp")?;
    let store = Arc::new(Store::open(data.path().join("diffity.db"))?);
    let manager = Arc::new(AgentManager::new(
        store.clone(),
        data.path().to_path_buf(),
        mcp_binary(),
    ));
    manager.on_threads_changed(Arc::new(|sid: &str| println!("[threads-changed] {sid}")));

    if let Ok(value) = std::env::var("SMOKE_PERMISSIONS") {
        store.set_setting(diffity_desktop_lib::agents::policy::PERMISSIONS_SETTING, &value)?;
    }
    for info in manager.list_agents(false).await? {
        println!("[agent] {info:?}");
    }
    let session = store.get_or_create_session(&repo_path, if guide_mode { &session_ref } else { "work" })?;
    let chat = manager
        .start_chat(StartChat {
            repo_path: repo_path.clone(),
            agent_id: agent.clone(),
            mode,
            session_id: session.id.clone(),
            title: None,
            kind: ChatKind::Run,
        })
        .await?;

    let prompts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let prompts_seen = prompts.clone();
    let (perm_tx, mut perm_rx) = tokio::sync::mpsc::unbounded_channel::<(String, Option<String>)>();
    let sink = Box::new(move |ev: AgentEvent| {
        match &ev {
            AgentEvent::Text { delta, .. } => print!("{delta}"),
            AgentEvent::Thought { .. } => {}
            other => println!(
                "\n[event] {}",
                serde_json::to_string(other).unwrap_or_default()
            ),
        }
        if let AgentEvent::PermissionRequest {
            request_id,
            options,
            ..
        } = &ev
        {
            prompts_seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let allow = options
                .iter()
                .find(|o| o.kind.starts_with("allow") && o.kind.ends_with("once"))
                .map(|o| o.id.clone());
            let _ = perm_tx.send((request_id.clone(), allow));
        }
    });
    let responder = manager.clone();
    tokio::spawn(async move {
        while let Some((id, option)) = perm_rx.recv().await {
            println!("[auto-permission] {id} -> {option:?}");
            let _ = responder.respond_permission(&id, option, false, false).await;
        }
    });

    let custom = args.next();
    let (text, action) = match mode {
        AgentMode::Ask => ("In one sentence: what does math.js do? Use no tools except reading that file.".to_string(), AgentAction::Chat),
        _ => (
            "Keep this very short: this diff is one tiny file. Leave at most one inline comment and one short general comment, then stop.".to_string(),
            AgentAction::Review { r#ref: "work".into(), focus: None, instructions: None, paths: Vec::new() },
        ),
    };
    let (text, action) = match custom {
        Some(c) => (c, AgentAction::Chat),
        None => (text, action),
    };
    let (text, action) = if thread_mode {
        let thread = store.create_thread(&diffity_desktop_lib::core::types::NewThread {
            session_id: session.id.clone(),
            file_path: "math.js".into(),
            side: diffity_desktop_lib::core::types::Side::New,
            start_line: 3,
            end_line: 3,
            body: format!("@{agent} why `<=` here? Keep it short."),
            severity: None,
            anchor_content: None,
            author_type: None,
            author_name: None,
            pending: None,
            view_ref: None,
            promoted_from: None,
            anchor_blob: None,
        })?;
        println!("[thread] created {} mentionsAgent={}", thread.id, thread.comments[0].mentions_agent);
        (String::new(), AgentAction::Thread { thread_id: thread.id })
    } else if guide_mode {
        (
            String::new(),
            AgentAction::Guide {
                r#ref: session_ref.clone(),
                title: std::env::var("SMOKE_PR_TITLE").ok(),
                description: std::env::var("SMOKE_PR_BODY").ok(),
            },
        )
    } else if resolve_mode {
        let thread = store.create_thread(&diffity_desktop_lib::core::types::NewThread {
            session_id: session.id.clone(),
            file_path: "math.js".into(),
            side: diffity_desktop_lib::core::types::Side::New,
            start_line: 3,
            end_line: 3,
            body: "Off-by-one: this should be `<`, not `<=`. Please fix.".into(),
            severity: None,
            anchor_content: None,
            author_type: None,
            author_name: None,
            pending: None,
            view_ref: None,
            promoted_from: None,
            anchor_blob: None,
        })?;
        println!("[thread] created {}", thread.id);
        (
            String::new(),
            AgentAction::Resolve {
                thread_id: Some(thread.id),
                thread_ids: vec![],
                note: None,
            },
        )
    } else {
        (text, action)
    };
    let model = diffity_desktop_lib::agents::RunModel {
        model: std::env::var("SMOKE_MODEL").ok(),
        effort: None,
    };
    let linked: Vec<diffity_desktop_lib::agents::LinkedProject> = std::env::var("SMOKE_LINKED")
        .unwrap_or_default()
        .split(',')
        .filter(|path| !path.trim().is_empty())
        .map(|path| diffity_desktop_lib::agents::LinkedProject {
            path: path.trim().into(),
            name: Path::new(path.trim()).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            reason: diffity_desktop_lib::agents::LinkReason::Mentioned,
        })
        .collect();
    let run = manager.send_prompt(&chat.id, text, vec![], None, vec![], action, model, linked, sink);
    let timeout = std::env::var("SMOKE_TIMEOUT").ok().and_then(|t| t.parse().ok()).unwrap_or(170);
    let outcome = tokio::time::timeout(Duration::from_secs(timeout), run).await;
    match outcome {
        Ok(Ok(())) => println!("\n[turn finished]"),
        Ok(Err(e)) => println!("\n[turn error] {e}"),
        Err(_) => {
            println!("\n[timeout] cancelling");
            manager.cancel_prompt(&chat.id).await?;
        }
    }

    for thread in store.list_threads(&session.id, None)? {
        for c in thread.comments.iter().skip(1) {
            println!("  [reply] {:?}/{}: {}", c.author_type, c.author_name, c.body);
        }
        let first = thread.comments.first();
        println!(
            "[thread] {} {}:{}-{} {:?} {:?} by {:?}/{}: {}",
            &thread.id[..8],
            thread.file_path,
            thread.start_line,
            thread.end_line,
            thread.side,
            thread.severity,
            first.map(|c| c.author_type),
            first.map(|c| c.author_name.as_str()).unwrap_or(""),
            first.map(|c| c.body.as_str()).unwrap_or("")
        );
    }
    if guide_mode {
        match store.get_guide(&session.id)? {
            Some(guide) => println!("[guide]\n{}", serde_json::to_string_pretty(&guide)?),
            None => println!("[guide] none saved"),
        }
    }
    if let Ok(contents) = std::fs::read_to_string(repo.join("math.js")) {
        println!("[math.js]\n{contents}");
    }
    println!(
        "[permission prompts shown] {}",
        prompts.load(std::sync::atomic::Ordering::SeqCst)
    );
    let messages = manager.get_chat_messages(&chat.id).await?;
    println!("[persisted messages] {}", messages.len());
    manager.shutdown().await;
    Ok(())
}
