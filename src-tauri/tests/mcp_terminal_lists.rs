use std::process::Stdio;
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

/// Protocol revision 2026-07-28, which `server/discover` advertises, requires `ttlMs` and `cacheScope` on list
/// results. Clients that validate them, such as OpenCode, otherwise drop the server.
#[tokio::test]
async fn terminal_list_results_carry_cache_fields() {
    let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_diffity-mcp"))
        .args(["--terminal", "--socket", "/nonexistent/diffity-mcp.sock"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap()).lines();
    let meta = json!({ "_meta": {
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientCapabilities": {},
        "io.modelcontextprotocol/clientInfo": { "name": "test", "version": "0" },
    }});
    for (id, method) in [(1, "server/discover"), (2, "tools/list"), (3, "prompts/list")] {
        let msg = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": meta });
        let mut line = msg.to_string();
        line.push('\n');
        stdin.write_all(line.as_bytes()).await.unwrap();
        stdin.flush().await.unwrap();
        let answer: Value = loop {
            let line = tokio::time::timeout(Duration::from_secs(10), stdout.next_line())
                .await
                .expect("timed out waiting for MCP response")
                .unwrap()
                .expect("diffity-mcp exited");
            let msg: Value = serde_json::from_str(&line).unwrap();
            if msg.get("id") == Some(&json!(id)) {
                break msg;
            }
        };
        if method == "server/discover" {
            let versions = answer["result"]["supportedVersions"].as_array().unwrap();
            assert!(versions.contains(&json!("2026-07-28")), "{answer}");
        } else {
            assert!(answer["result"]["ttlMs"].is_u64(), "{method}: {answer}");
            assert_eq!(answer["result"]["cacheScope"], "private", "{method}: {answer}");
        }
    }
}
