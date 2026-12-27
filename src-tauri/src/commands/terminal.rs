//! Settings → Terminal: lets agents the user runs in a terminal reach Diffity (`diffity-mcp --terminal`), and
//! installs the `diffity` command.

use std::path::Path;
use std::process::Output;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::State;

use crate::agents::detect::find_in_path;
use crate::cli_install;
use crate::core::AppError;
use crate::state::AppState;

/// Terminal agents Diffity can register itself with, through their own `mcp add` command.
#[derive(Deserialize, Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum TerminalAgent {
    Claude,
    Codex,
    Pi,
    Antigravity,
}

impl TerminalAgent {
    const ALL: [TerminalAgent; 4] = [TerminalAgent::Claude, TerminalAgent::Codex, TerminalAgent::Pi, TerminalAgent::Antigravity];

    fn cli(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Pi => "pi",
            Self::Antigravity => "agy",
        }
    }

    /// `mcp add` for every project, replacing an earlier registration. pi offers a server's tools through its
    /// codemode script tool unless they are `direct`.
    fn add_args<'a>(self, server: &'a str, command: &'a [String]) -> Vec<&'a str> {
        let mut args = vec!["mcp", "add"];
        match self {
            Self::Claude => args.extend(["--scope", "user", server]),
            Self::Codex | Self::Antigravity => args.push(server),
            Self::Pi => args.extend([server, "--exposure", "direct"]),
        }
        args.push("--");
        args.extend(command.iter().map(String::as_str));
        args
    }

    /// The server's name in the agent's config. pi's is `diffity-terminal` for registrations made before the in-app
    /// server became `diffity_app`.
    fn server(self) -> &'static str {
        match (self, crate::dev_build()) {
            (Self::Pi, false) => crate::agents::pi::TERMINAL_SERVER,
            _ => server_name(),
        }
    }

    fn remove_args(self, server: &str) -> Vec<&str> {
        match self {
            Self::Claude => vec!["mcp", "remove", "--scope", "user", server],
            Self::Codex | Self::Pi | Self::Antigravity => vec!["mcp", "remove", server],
        }
    }
}



#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalAgentStatus {
    agent: TerminalAgent,
    /// The agent's command was found on PATH.
    found: bool,
    connected: bool,
    outdated: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CliCommandStatus {
    name: String,
    path: String,
    installed: bool,
    broken: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalStatus {
    allowed: bool,
    /// The MCP server's name in agent configs: `diffity`, or `diffity-dev` for the dev build.
    server_name: String,
    /// The command agents run, then its arguments, for setups Diffity can't write itself.
    command: Vec<String>,
    agents: Vec<TerminalAgentStatus>,
    cli: CliCommandStatus,
}

fn server_name() -> &'static str {
    if crate::dev_build() {
        "diffity-dev"
    } else {
        "diffity"
    }
}

fn mcp_command(state: &AppState) -> Vec<String> {
    let mut command = vec![
        state.agents.mcp_binary().to_string_lossy().into_owned(),
        "--terminal".into(),
        "--socket".into(),
        state.agents.socket_path().to_string_lossy().into_owned(),
    ];
    if crate::dev_build() {
        command.extend(["--scheme".into(), "diffity-dev".into()]);
    }
    command
}

/// Runs an agent's CLI, giving up after a while so a hung CLI can't hang Settings.
fn run(program: &Path, args: &[&str]) -> Result<Output, AppError> {
    let mut child = crate::host_process::command(program)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| AppError::internal(format!("could not run {}: {e}", program.display())))?;
    let started = std::time::Instant::now();
    loop {
        if child.try_wait().map_err(|e| AppError::internal(e.to_string()))?.is_some() {
            return child.wait_with_output().map_err(|e| AppError::internal(e.to_string()));
        }
        if started.elapsed() > Duration::from_secs(20) {
            let _ = child.kill();
            return Err(AppError::internal(format!("{} did not answer", program.display())));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Registration {
    Missing,
    Unreadable,
    Command(String),
}

impl Registration {
    fn outdated(&self, expected: &[String]) -> bool {
        matches!(self, Self::Command(line) if *line != expected.join(" "))
    }
}

fn json_registration(server: &Value) -> Registration {
    let Some(command) = server["command"].as_str() else {
        return Registration::Unreadable;
    };
    let args = server["args"].as_array().into_iter().flatten().filter_map(Value::as_str);
    Registration::Command(std::iter::once(command).chain(args).collect::<Vec<_>>().join(" "))
}

fn claude_registration(output: &str) -> Registration {
    let field = |name: &str| output.lines().find_map(|line| line.trim().strip_prefix(name)).map(str::trim);
    let Some(command) = field("Command:").filter(|command| !command.is_empty()) else {
        return Registration::Unreadable;
    };
    let args = field("Args:").unwrap_or_default();
    Registration::Command(format!("{command} {args}").trim().to_string())
}

fn registration(agent: TerminalAgent, cli: &Path) -> Registration {
    let get = |extra: &[&str]| {
        let args = [&["mcp", "get", agent.server()], extra].concat();
        let out = run(cli, &args).ok().filter(|out| out.status.success())?;
        Some(String::from_utf8_lossy(&out.stdout).into_owned())
    };
    match agent {
        // pi has no `mcp get`, and `mcp list` connects to every server, so its config file is read instead.
        TerminalAgent::Pi => crate::agents::pi::user_mcp_server(agent.server()).map_or(Registration::Missing, |server| json_registration(&server)),
        TerminalAgent::Antigravity => {
            crate::agents::antigravity::user_mcp_server(agent.server()).map_or(Registration::Missing, |server| json_registration(&server))
        }
        TerminalAgent::Claude => get(&[]).map_or(Registration::Missing, |out| claude_registration(&out)),
        TerminalAgent::Codex => match get(&["--json"]) {
            Some(out) => serde_json::from_str::<Value>(&out).map_or(Registration::Unreadable, |json| json_registration(&json["transport"])),
            None => get(&[]).map_or(Registration::Missing, |_| Registration::Unreadable),
        },
    }
}

fn agent_status(agent: TerminalAgent, command: &[String]) -> TerminalAgentStatus {
    let Some(cli) = find_in_path(agent.cli()) else {
        return TerminalAgentStatus { agent, found: false, connected: false, outdated: false };
    };
    let registered = registration(agent, &cli);
    TerminalAgentStatus { agent, found: true, connected: registered != Registration::Missing, outdated: registered.outdated(command) }
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T, AppError> + Send + 'static) -> Result<T, AppError> {
    tokio::task::spawn_blocking(f).await.map_err(|e| AppError::internal(e.to_string()))?
}

#[tauri::command]
pub async fn terminal_status(state: State<'_, AppState>) -> Result<TerminalStatus, AppError> {
    let allowed = state.agents.terminal_allowed();
    let command = mcp_command(&state);
    let expected = command.clone();
    let agents = blocking(move || {
        let handles: Vec<_> = TerminalAgent::ALL
            .into_iter()
            .map(|agent| {
                let expected = expected.clone();
                std::thread::spawn(move || agent_status(agent, &expected))
            })
            .collect();
        Ok(handles.into_iter().filter_map(|h| h.join().ok()).collect())
    })
    .await?;
    let cli = cli_install::status();
    Ok(TerminalStatus {
        allowed,
        server_name: server_name().into(),
        command,
        agents,
        cli: CliCommandStatus { name: cli.name.into(), path: cli.path.to_string_lossy().into_owned(), installed: cli.installed, broken: cli.broken },
    })
}

#[tauri::command]
pub fn terminal_set_allowed(state: State<'_, AppState>, allowed: bool) -> Result<(), AppError> {
    state.agents.set_terminal_allowed(allowed)
}

/// Registers Diffity with the agent for every project (replacing an earlier registration) and allows terminal
/// agents: the click is the consent.
#[tauri::command]
pub async fn terminal_connect(state: State<'_, AppState>, agent: TerminalAgent) -> Result<(), AppError> {
    let command = mcp_command(&state);
    blocking(move || {
        let cli = find_in_path(agent.cli()).ok_or_else(|| AppError::new("not_found", format!("`{}` isn't on your PATH.", agent.cli())))?;
        let _ = run(&cli, &agent.remove_args(agent.server()));
        let out = run(&cli, &agent.add_args(agent.server(), &command))?;
        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr);
            let stdout = String::from_utf8_lossy(&out.stdout);
            let detail = if stderr.trim().is_empty() { stdout } else { stderr };
            return Err(AppError::internal(format!("`{} mcp add` failed: {}", agent.cli(), detail.trim())));
        }
        Ok(())
    })
    .await?;
    state.agents.set_terminal_allowed(true)
}

#[tauri::command]
pub async fn terminal_disconnect(agent: TerminalAgent) -> Result<(), AppError> {
    blocking(move || {
        let cli = find_in_path(agent.cli()).ok_or_else(|| AppError::new("not_found", format!("`{}` isn't on your PATH.", agent.cli())))?;
        let out = run(&cli, &agent.remove_args(agent.server()))?;
        if !out.status.success() && registration(agent, &cli) != Registration::Missing {
            return Err(AppError::internal(format!("`{} mcp remove` failed: {}", agent.cli(), String::from_utf8_lossy(&out.stderr).trim())));
        }
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn terminal_install_cli() -> Result<String, AppError> {
    blocking(|| cli_install::install().map_err(AppError::internal)).await
}

#[tauri::command]
pub async fn terminal_uninstall_cli() -> Result<(), AppError> {
    blocking(|| cli_install::uninstall().map_err(AppError::internal)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn expected() -> Vec<String> {
        ["/Applications/Diffity.app/Contents/MacOS/diffity-mcp", "--terminal", "--socket", "/Users/a/Library/Application Support/x/mcp.sock"]
            .map(String::from)
            .to_vec()
    }

    #[test]
    fn claude_is_outdated_when_it_runs_another_binary() {
        let output = |command: &str| {
            format!("diffity:\n  Scope: User config\n  Type: stdio\n  Command: {command}\n  Args: --terminal --socket /Users/a/Library/Application Support/x/mcp.sock\n\nTo remove this server, run: claude mcp remove diffity -s user\n")
        };
        assert!(!claude_registration(&output("/Applications/Diffity.app/Contents/MacOS/diffity-mcp")).outdated(&expected()));
        assert!(claude_registration(&output("/old/diffity-mcp")).outdated(&expected()));
        assert_eq!(claude_registration("diffity:\n  Type: http\n  URL: http://x\n"), Registration::Unreadable);
    }

    #[test]
    fn json_configs_are_compared_with_their_arguments() {
        let all = expected();
        let server = |command: &str, args: &[String]| serde_json::json!({ "command": command, "args": args });
        assert!(!json_registration(&server(&all[0], &all[1..])).outdated(&all));
        assert!(json_registration(&server("/old/diffity-mcp", &all[1..])).outdated(&all));
        assert!(json_registration(&server(&all[0], &[])).outdated(&all));
        assert_eq!(json_registration(&Value::Null), Registration::Unreadable);
    }

    #[test]
    fn an_unknown_setup_is_left_alone() {
        assert!(!Registration::Unreadable.outdated(&expected()));
        assert!(!Registration::Missing.outdated(&expected()));
    }
}
