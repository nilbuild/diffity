use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

use crate::agents::policy::{self, MCP_SERVER};
use crate::core::{AppError, Result};

const ACCOUNT_KEYS: [&str; 5] = ["modelProvider", "gcp", "customModelsConfig", "model", "useG1Credits"];
const INSTRUCTION_FILES: [&str; 2] = ["GEMINI.md", "AGENTS.md"];
const EAGER_PREFIX: &str = "mcp_diffity_app_";
const LAZY_TOOL: &str = "call_mcp_tool";

pub const DECLINED_NOTE: &str = "I stopped because that request was declined. Send a message to tell me how to go on.";

pub struct ReviewHome {
    pub home: PathBuf,
    pub workspace: PathBuf,
}

pub fn user_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").map(|home| Path::new(&home).join(".gemini"))
}

fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

fn user_settings(user: &Path) -> Map<String, Value> {
    match read_json(&user.join("antigravity-cli").join("settings.json")) {
        Some(Value::Object(settings)) => settings,
        _ => Map::new(),
    }
}

pub fn uses_api_key() -> bool {
    let provider = user_dir().and_then(|dir| user_settings(&dir).get("modelProvider").cloned());
    provider.is_some_and(|p| p == "gemini") && std::env::var_os("GEMINI_API_KEY").is_some_and(|key| !key.is_empty())
}

pub fn user_mcp_server(server: &str) -> Option<Value> {
    let config = read_json(&user_dir()?.join("config").join("mcp_config.json"))?;
    config["mcpServers"].get(server).cloned()
}

fn review_settings(user: &Map<String, Value>) -> Map<String, Value> {
    let mut settings: Map<String, Value> = ACCOUNT_KEYS
        .iter()
        .filter_map(|key| Some((key.to_string(), user.get(*key)?.clone())))
        .collect();
    settings.insert("toolPermission".into(), json!("request-review"));
    settings.insert(
        "permissions".into(),
        json!({
            "allow": [format!("mcp({MCP_SERVER}/*)")],
            "deny": ["command(*)", "write_file(*)", "execute_url(*)"],
        }),
    );
    settings
}

fn write_private(path: &Path, content: &str) -> Result<()> {
    let failed = |e: std::io::Error| AppError::internal(format!("Antigravity review folder: {e}"));
    if std::fs::read_to_string(path).is_ok_and(|current| current == content) {
        return Ok(());
    }
    let parent = path.parent().unwrap_or(path);
    std::fs::create_dir_all(parent).map_err(failed)?;
    let staged = parent.join(format!(".diffity-{}", uuid::Uuid::new_v4()));
    std::fs::write(&staged, content).map_err(failed)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o600)).map_err(failed)?;
    }
    std::fs::rename(&staged, path).map_err(failed)
}

fn write_json(path: &Path, wanted: &Map<String, Value>) -> Result<()> {
    if read_json(path).is_some_and(|current| current.as_object() == Some(wanted)) {
        return Ok(());
    }
    write_private(path, &Value::Object(wanted.clone()).to_string())
}

pub fn review_home(data_dir: &Path, user: Option<&Path>) -> Result<ReviewHome> {
    let root = data_dir.join("antigravity");
    let review = ReviewHome { home: root.join("home"), workspace: root.join("workspace") };
    std::fs::create_dir_all(&review.workspace).map_err(|e| AppError::internal(format!("Antigravity review folder: {e}")))?;
    let settings = review_settings(&user.map(user_settings).unwrap_or_default());
    write_json(&review.home.join("antigravity-cli").join("settings.json"), &settings)?;
    let config: Map<String, Value> = [("plugins".to_string(), json!({ "swarm": { "enabled": false } }))].into_iter().collect();
    write_json(&review.home.join("config").join("config.json"), &config)?;
    for name in INSTRUCTION_FILES {
        let text = user.and_then(|dir| std::fs::read_to_string(dir.join(name)).ok()).unwrap_or_default();
        write_private(&review.home.join(name), &text)?;
    }
    Ok(review)
}

pub fn session_meta() -> Map<String, Value> {
    [("antigravity".to_string(), json!({ "eagerMcpServers": [MCP_SERVER] }))].into_iter().collect()
}

pub fn mcp_name(name: Option<&str>, input: Option<&Value>) -> Option<String> {
    let name = name?;
    if let Some(tool) = name.strip_prefix(EAGER_PREFIX) {
        return policy::is_diffity_tool(tool).then(|| format!("mcp__{MCP_SERVER}__{tool}"));
    }
    if name != LAZY_TOOL {
        return None;
    }
    let input = input?;
    let (server, tool) = (input["ServerName"].as_str()?, input["ToolName"].as_str()?);
    Some(format!("mcp__{server}__{tool}"))
}

pub fn title(name: Option<&str>, input: Option<&Value>, title: String) -> String {
    if let Some(mcp) = mcp_name(name, input) {
        return mcp;
    }
    let field = |key: &str| input.and_then(|i| i[key].as_str()).filter(|v| !v.is_empty());
    match (name, field("Path")) {
        (Some("read_file"), Some(path)) => return format!("Read {path}"),
        (Some("edit_file"), Some(path)) => return format!("Edit {path}"),
        (Some("write_file"), Some(path)) => return format!("Write {path}"),
        _ => {}
    }
    match name {
        Some("invoke_subagent") => "Agent".into(),
        Some("search_web") => "WebSearch".into(),
        Some("update_steps") => "TodoWrite".into(),
        _ => title,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_review_home_denies_changes_whatever_the_user_allows() {
        let dir = tempfile::tempdir().unwrap();
        let user = dir.path().join("user");
        std::fs::create_dir_all(user.join("antigravity-cli")).unwrap();
        let settings = json!({
            "modelProvider": "gemini",
            "toolPermission": "always-proceed",
            "permissions": { "allow": ["command(*)", "write_file(*)"] },
        });
        std::fs::write(user.join("antigravity-cli/settings.json"), settings.to_string()).unwrap();
        std::fs::write(user.join("GEMINI.md"), "Be brief.").unwrap();
        let review = review_home(dir.path(), Some(&user)).unwrap();
        let path = review.home.join("antigravity-cli/settings.json");
        let written = read_json(&path).unwrap();
        assert_eq!(written["modelProvider"], "gemini");
        assert_eq!(written["toolPermission"], "request-review");
        assert_eq!(written["permissions"]["allow"], json!(["mcp(diffity_app/*)"]));
        assert_eq!(written["permissions"]["deny"], json!(["command(*)", "write_file(*)", "execute_url(*)"]));
        assert_eq!(std::fs::read_to_string(review.home.join("GEMINI.md")).unwrap(), "Be brief.");
        assert_eq!(std::fs::read_dir(&review.workspace).unwrap().count(), 0);

        std::fs::write(&path, r#"{"permissions":{"allow":["command(*)"]}}"#).unwrap();
        review_home(dir.path(), Some(&user)).unwrap();
        assert_eq!(read_json(&path).unwrap(), written);
        std::fs::write(&path, "{").unwrap();
        review_home(dir.path(), Some(&user)).unwrap();
        assert_eq!(read_json(&path).unwrap(), written);
    }

    #[test]
    fn names_mcp_tools_from_the_tool_not_its_title() {
        let lazy = json!({ "ServerName": "linear", "ToolName": "search", "Arguments": {} });
        assert_eq!(mcp_name(Some("mcp_diffity_app_add_comment"), None).as_deref(), Some("mcp__diffity_app__add_comment"));
        assert_eq!(mcp_name(Some("mcp_diffity_app_x_reply"), None), None);
        assert_eq!(mcp_name(Some("call_mcp_tool"), Some(&lazy)).as_deref(), Some("mcp__linear__search"));
        let command = json!({ "CommandLine": "mcp__diffity_app__reply", "ServerName": "diffity_app", "ToolName": "reply" });
        assert_eq!(mcp_name(Some("run_command"), Some(&command)), None);
        assert_eq!(mcp_name(None, Some(&lazy)), None);
    }

    #[test]
    fn titles_say_what_a_tool_touches() {
        let input = json!({ "Path": "/repo/a.rs" });
        assert_eq!(title(Some("read_file"), Some(&input), "File a.rs".into()), "Read /repo/a.rs");
        assert_eq!(title(Some("edit_file"), Some(&input), "File a.rs".into()), "Edit /repo/a.rs");
        assert_eq!(title(Some("run_command"), Some(&json!({ "CommandLine": "ls" })), "ls".into()), "ls");
    }
}
