use std::process::Stdio;
use std::time::Duration;

use serde::Serialize;
use serde_json::Value;
use tokio::io::AsyncWriteExt;

use crate::core::{AppError, Result};

const TIMEOUT: Duration = Duration::from_secs(45);
/// Rows per page, GitLab's maximum.
pub const PER_PAGE: usize = 100;

/// A GitLab instance `glab` knows about.
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct GlabHost {
    pub host: String,
    pub user: Option<String>,
    pub authenticated: bool,
}

/// Percent-encodes a path segment or query value (`group/project` → `group%2Fproject`).
pub fn encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn command(args: &[&str]) -> tokio::process::Command {
    let mut cmd = crate::host_process::tokio_command("glab");
    // Outside any repository, so glab never fills in a host or placeholders from the folder it runs in.
    cmd.args(args).current_dir(std::env::temp_dir()).env("NO_COLOR", "1").env("GLAB_CHECK_UPDATE", "false").kill_on_drop(true);
    cmd
}

fn missing(e: std::io::Error) -> AppError {
    AppError::new("glab_missing", format!("Could not run `glab`: {e}. Install the GitLab CLI and run `glab auth login`."))
}

/// Parses `glab auth status --all --output json`.
pub fn parse_hosts(text: &str) -> Vec<GlabHost> {
    let Ok(value) = serde_json::from_str::<Value>(text.trim()) else {
        return Vec::new();
    };
    value["hosts"]
        .as_array()
        .map(|hosts| {
            hosts
                .iter()
                .filter_map(|entry| {
                    let host = entry["host"].as_str()?.to_ascii_lowercase();
                    let user = entry["user"].as_str().filter(|user| !user.is_empty()).map(str::to_string);
                    Some(GlabHost { host, authenticated: entry["state"].as_str() == Some("success") && user.is_some(), user })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The GitLab instances glab is set up for, and whether each sign-in still works. Empty when glab isn't installed.
pub async fn hosts() -> Vec<GlabHost> {
    let run = command(&["auth", "status", "--all", "--output", "json"]).stdin(Stdio::null()).stderr(Stdio::null()).output();
    match tokio::time::timeout(TIMEOUT, run).await {
        Ok(Ok(out)) => parse_hosts(&String::from_utf8_lossy(&out.stdout)),
        _ => Vec::new(),
    }
}

/// The HTTP status in glab's error line (`glab: 404 Project Not Found (HTTP 404)`).
pub fn http_status(stderr: &str) -> Option<u16> {
    let (_, rest) = stderr.rsplit_once("(HTTP ")?;
    rest.split(')').next()?.trim().parse().ok()
}

fn error_message(stdout: &str, stderr: &str) -> String {
    if let Ok(value) = serde_json::from_str::<Value>(stdout.trim()) {
        for key in ["message", "error_description", "error"] {
            match &value[key] {
                Value::String(text) if !text.is_empty() => return text.clone(),
                Value::Null => {}
                Value::String(_) => {}
                other => return other.to_string(),
            }
        }
    }
    let line = stderr.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or("glab failed");
    line.strip_prefix("glab: ").unwrap_or(line).to_string()
}

/// Turns a failed `glab api` call into the app's error codes.
pub fn api_error(host: &str, stdout: &str, stderr: &str) -> AppError {
    let message = error_message(stdout, stderr);
    match http_status(stderr) {
        Some(401) => AppError::new("unauthorized", format!("GitLab rejected the sign-in for {host}. Run `glab auth login --hostname {host}`.")),
        Some(404) => AppError::not_found(format!("GitLab: {message}")),
        Some(status) => AppError::new("gitlab", format!("GitLab returned {status}: {message}")),
        None if stderr.to_ascii_lowercase().contains("401") || message.to_ascii_lowercase().contains("unauthorized") => {
            AppError::new("unauthorized", format!("Not signed in to {host}. Run `glab auth login --hostname {host}`."))
        }
        None => AppError::new("gitlab", message),
    }
}

pub fn dry_run() -> bool {
    crate::github::graphql::dry_run()
}

/// One GitLab REST call through `glab api`. `path` is relative to `/api/v4/`; a body is sent as JSON on stdin.
pub async fn api(host: &str, method: &str, path: &str, body: Option<&Value>) -> Result<Value> {
    if method != "GET" && dry_run() {
        tracing::warn!(target: "github_dry_run", "not sent: {method} {path} {}", body.map(|body| body.to_string()).unwrap_or_default());
        return Err(AppError::new("dry_run", "DIFFITY_GITHUB_DRY_RUN=1: GitLab request logged, not sent"));
    }
    let mut args = vec!["api", "--hostname", host, "--method", method, path];
    if body.is_some() {
        args.extend(["--input", "-"]);
    }
    let mut cmd = command(&args);
    cmd.stdin(if body.is_some() { Stdio::piped() } else { Stdio::null() }).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(missing)?;
    if let (Some(body), Some(mut stdin)) = (body, child.stdin.take()) {
        let text = body.to_string();
        stdin.write_all(text.as_bytes()).await.map_err(|e| AppError::new("gitlab", e.to_string()))?;
        drop(stdin);
    }
    let out = tokio::time::timeout(TIMEOUT, child.wait_with_output())
        .await
        .map_err(|_| AppError::new("gitlab", format!("{host} did not answer in time")))?
        .map_err(|e| AppError::new("gitlab", e.to_string()))?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    if !out.status.success() {
        return Err(api_error(host, &stdout, &String::from_utf8_lossy(&out.stderr)));
    }
    if stdout.trim().is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_str(stdout.trim()).map_err(|e| AppError::new("gitlab", format!("unexpected GitLab response: {e}")))
}

pub async fn get(host: &str, path: &str) -> Result<Value> {
    api(host, "GET", path, None).await
}

/// Every row of a list endpoint, at most `max_pages` pages of 100. `path` may already carry a query string.
pub async fn get_all(host: &str, path: &str, max_pages: usize) -> Result<Vec<Value>> {
    let join = if path.contains('?') { '&' } else { '?' };
    let mut rows = Vec::new();
    for page in 1..=max_pages {
        let value = get(host, &format!("{path}{join}per_page={PER_PAGE}&page={page}")).await?;
        let Value::Array(items) = value else {
            return Err(AppError::new("gitlab", "unexpected GitLab response: expected a list"));
        };
        let last = items.len() < PER_PAGE;
        rows.extend(items);
        if last {
            break;
        }
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_project_paths() {
        assert_eq!(encode("group/sub/my.proj"), "group%2Fsub%2Fmy.proj");
        assert_eq!(encode("feat/a b:c"), "feat%2Fa%20b%3Ac");
    }

    #[test]
    fn reads_hosts_without_tokens() {
        let text = r#"{"hosts":[{"host":"gitlab.com","state":"error","error":"401","token_source":"none"},
            {"host":"GitLab.Example.org","state":"success","user":"mira","token_source":"config_file"}]}"#;
        assert_eq!(
            parse_hosts(text),
            vec![
                GlabHost { host: "gitlab.com".into(), user: None, authenticated: false },
                GlabHost { host: "gitlab.example.org".into(), user: Some("mira".into()), authenticated: true },
            ]
        );
        assert!(parse_hosts("not json").is_empty());
    }

    #[test]
    fn maps_errors() {
        let e = api_error("h", r#"{"message":"404 Project Not Found"}"#, "glab: 404 Project Not Found (HTTP 404)\n");
        assert_eq!(e.code, "not_found");
        assert_eq!(api_error("h", "", "glab: 401 Unauthorized (HTTP 401)").code, "unauthorized");
        let e = api_error("h", r#"{"message":{"position":["is incomplete"]}}"#, "glab: bad (HTTP 400)");
        assert_eq!(e.code, "gitlab");
        assert!(e.message.contains("is incomplete"), "{}", e.message);
        assert_eq!(http_status("nothing"), None);
    }
}
