//! MCP Apps (SEP-1865) wire tests: the built `ontrack-mcp` binary
//! is driven over stdio with raw JSON-RPC frames, once by a client
//! that negotiates the `io.modelcontextprotocol/ui` extension and
//! once by one that does not.
//!
//! Validation — discover advertises the extension and the
//! resources capability; `resources/list` serves exactly the one
//! status board with the Apps `_meta`; `resources/read` renders it
//! from a live `app_status` snapshot; the `app_status` tool
//! definition carries `_meta.ui.resourceUri`.
//! Structural degradation — the unnegotiated session's `app_status`
//! result is byte-identical to the negotiated session's.
//! Adversarial — an unknown resource URI is a typed -32602
//! refusal; a URI-less read is refused, never served.

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::time::Duration;

use serde_json::{json, Value};

const TIMEOUT: Duration = Duration::from_secs(60);
const UI_EXTENSION: &str = "io.modelcontextprotocol/ui";
const APPS_MIME: &str = "text/html;profile=mcp-app";

fn modern_meta() -> Value {
    json!({
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientInfo": {"name": "ontrack-apps-test", "version": "0.2.0"},
        "io.modelcontextprotocol/clientCapabilities": {}
    })
}

fn negotiating_meta() -> Value {
    json!({
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientInfo": {"name": "ontrack-apps-test", "version": "0.2.0"},
        "io.modelcontextprotocol/clientCapabilities": {
            "extensions": { UI_EXTENSION: {"mimeTypes": [APPS_MIME]} }
        }
    })
}

struct Wire {
    child: Child,
    stdin: ChildStdin,
    lines: Receiver<String>,
    next_id: i64,
}

impl Wire {
    fn spawn() -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_ontrack-mcp"))
            .arg("serve-stdio")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn ontrack-mcp");
        let stdin = child.stdin.take().expect("stdin");
        let stdout = child.stdout.take().expect("stdout");
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                match line {
                    Ok(l) => {
                        if tx.send(l).is_err() {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            child,
            stdin,
            lines: rx,
            next_id: 0,
        }
    }

    fn send_raw(&mut self, frame: &str) {
        writeln!(self.stdin, "{frame}").expect("write frame");
        self.stdin.flush().expect("flush");
    }

    fn rpc(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        let id = self.next_id;
        let frame = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        self.send_raw(&frame.to_string());
        loop {
            let line = self
                .lines
                .recv_timeout(TIMEOUT)
                .unwrap_or_else(|_| panic!("timed out waiting for response to {method}"));
            let value: Value = serde_json::from_str(&line)
                .unwrap_or_else(|e| panic!("non-JSON frame from server: {line} ({e})"));
            if value.get("id").and_then(Value::as_i64) == Some(id) {
                return value;
            }
        }
    }
}

impl Drop for Wire {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn call_app_status(wire: &mut Wire, meta: Value) -> Value {
    let resp = wire.rpc(
        "tools/call",
        json!({"_meta": meta, "name": "app_status", "arguments": {}}),
    );
    resp.pointer("/result")
        .unwrap_or_else(|| panic!("app_status failed: {resp}"))
        .clone()
}

fn assert_apps_meta(meta: &Value, where_: &str) {
    let csp = meta
        .pointer("/ui/csp")
        .unwrap_or_else(|| panic!("{where_} lacks the Apps CSP _meta: {meta}"));
    for key in [
        "connectDomains",
        "resourceDomains",
        "frameDomains",
        "baseUriDomains",
    ] {
        assert_eq!(
            csp.get(key),
            Some(&json!([])),
            "{where_} CSP {key} must be empty: {meta}"
        );
    }
    assert_eq!(
        meta.pointer("/ui/permissions"),
        Some(&json!({})),
        "{where_} permissions must be empty: {meta}"
    );
}

#[test]
fn negotiated_session_discovers_and_reads_the_status_board() {
    let mut wire = Wire::spawn();
    let meta = negotiating_meta();

    // Discover: the extension and the resources capability are
    // advertised alongside tools.
    let resp = wire.rpc("server/discover", json!({"_meta": meta}));
    let caps = resp
        .pointer("/result/capabilities")
        .unwrap_or_else(|| panic!("discover failed: {resp}"));
    assert_eq!(
        caps["extensions"][UI_EXTENSION]["mimeTypes"],
        json!([APPS_MIME]),
        "discover must advertise the Apps extension: {caps}"
    );
    assert!(caps.get("tools").is_some(), "tools capability: {caps}");
    assert!(
        caps.get("resources").is_some(),
        "resources capability: {caps}"
    );

    // tools/list: app_status links the surface; the inventory is
    // still exactly ONTrack's six tools.
    let resp = wire.rpc("tools/list", json!({"_meta": meta}));
    let tools = resp
        .pointer("/result/tools")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("tools/list failed: {resp}"));
    let names: Vec<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
    assert_eq!(names, ontrack_mcp::TOOL_NAMES);
    let app_status = tools
        .iter()
        .find(|t| t["name"] == "app_status")
        .expect("app_status listed");
    assert_eq!(
        app_status.pointer("/_meta/ui/resourceUri"),
        Some(&json!(ontrack_mcp::app::STATUS_BOARD_URI)),
        "app_status must carry the surface link: {app_status}"
    );

    // resources/list: exactly the one surface, Apps MIME, Apps _meta.
    let resp = wire.rpc("resources/list", json!({"_meta": meta}));
    let resources = resp
        .pointer("/result/resources")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("resources/list failed: {resp}"));
    assert_eq!(resources.len(), 1, "exactly one surface: {resources:?}");
    let board = &resources[0];
    assert_eq!(board["uri"], json!(ontrack_mcp::app::STATUS_BOARD_URI));
    assert_eq!(board["mimeType"], json!(APPS_MIME));
    assert_apps_meta(&board["_meta"], "resources/list entry");

    // resources/read: the rendered page carries the live snapshot.
    let resp = wire.rpc(
        "resources/read",
        json!({"_meta": meta, "uri": ontrack_mcp::app::STATUS_BOARD_URI}),
    );
    let contents = resp
        .pointer("/result/contents")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("resources/read failed: {resp}"));
    assert_eq!(contents.len(), 1);
    let page = &contents[0];
    assert_eq!(page["uri"], json!(ontrack_mcp::app::STATUS_BOARD_URI));
    assert_eq!(page["mimeType"], json!(APPS_MIME));
    assert_apps_meta(&page["_meta"], "resources/read content");
    let html = page["text"].as_str().expect("page text");
    assert!(
        html.contains(&format!(
            "\"server_version\":\"{}\"",
            env!("CARGO_PKG_VERSION")
        )),
        "page must embed the live snapshot: {html}"
    );
    assert!(html.contains("\"app\":\"OnTrack\""), "{html}");
    for name in ontrack_mcp::TOOL_NAMES {
        assert!(html.contains(name), "page lists tool {name}: {html}");
    }
    assert_eq!(
        html.matches("</script>").count(),
        2,
        "payload escaping keeps the template's own two closers only"
    );
}

#[test]
fn unnegotiated_app_status_is_byte_identical() {
    let mut negotiated = Wire::spawn();
    let with_ui = call_app_status(&mut negotiated, negotiating_meta());
    let mut plain = Wire::spawn();
    let without_ui = call_app_status(&mut plain, modern_meta());
    assert_eq!(
        with_ui, without_ui,
        "negotiation must not change the app_status result"
    );
    let text = with_ui
        .pointer("/content/0/text")
        .and_then(Value::as_str)
        .expect("app_status carries text content");
    assert!(text.contains("\"server_name\":\"ontrack-mcp\""), "{text}");
}

#[test]
fn unknown_resource_uri_is_a_typed_refusal() {
    let mut wire = Wire::spawn();
    let resp = wire.rpc(
        "resources/read",
        json!({"_meta": negotiating_meta(), "uri": "ui://ontrack-mcp/nope"}),
    );
    let error = resp
        .get("error")
        .unwrap_or_else(|| panic!("unknown URI must be refused: {resp}"));
    assert_eq!(error["code"], json!(-32602), "typed refusal: {error}");
    assert!(
        error["message"]
            .as_str()
            .is_some_and(|m| m.contains("unknown resource: ui://ontrack-mcp/nope")),
        "refusal names the URI: {error}"
    );
}

#[test]
fn uri_less_read_is_refused() {
    let mut wire = Wire::spawn();
    let resp = wire.rpc("resources/read", json!({"_meta": negotiating_meta()}));
    let error = resp
        .get("error")
        .unwrap_or_else(|| panic!("URI-less read must be refused: {resp}"));
    // Measured SDK behaviour: this server carries no era guard, so
    // the refusal comes from rmcp's request decoding — a params
    // frame that cannot decode to ReadResourceRequestParams is
    // refused -32601 naming the method, never served. (The pilot's
    // guard answers -32602 with its own message; the refusal class
    // is the same: typed, and the read never happens.)
    assert_eq!(error["code"], json!(-32601), "typed refusal: {error}");
    assert_eq!(
        error["message"],
        json!("resources/read"),
        "refusal names the method: {error}"
    );
}
