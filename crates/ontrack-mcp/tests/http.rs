//! HTTP transport tests: the loopback Streamable HTTP endpoint with
//! bearer-token auth, driven with a real HTTP client.
//!
//! Validation — a token-carrying modern client discovers the server
//! (2026-07-28 only) and calls a tool end-to-end with per-request
//! `_meta`.
//! Adversarial — no token → 401; wrong token → 401; a modern-shaped
//! request missing its per-request protocol metadata is rejected by
//! the transport (stateless metadata is required by design); a
//! legacy `initialize` never produces a session or a success.

use std::time::Duration;

use serde_json::{json, Value};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

const TOKEN: &str = "qa-token-0123456789abcdef";

fn modern_meta() -> Value {
    json!({
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientInfo": {"name": "ontrack-http-test", "version": "2.0.0"},
        "io.modelcontextprotocol/clientCapabilities": {}
    })
}

async fn spawn_server() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let cancel = CancellationToken::new();
    tokio::spawn(ontrack_mcp::http::serve_http(listener, TOKEN, cancel));
    // Give the server a moment to start accepting.
    tokio::time::sleep(Duration::from_millis(150)).await;
    format!("http://{addr}/mcp")
}

fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .expect("client")
}

async fn post(url: &str, token: Option<&str>, body: Value) -> (u16, Value) {
    post_versioned(url, token, body, "2026-07-28").await
}

/// POST one JSON-RPC frame with the modern spec's standard headers
/// (SEP-2243: `Mcp-Method`, `Mcp-Name` for tool calls, and
/// `MCP-Protocol-Version`) — the header discipline rmcp requires
/// on the stateless path.
async fn post_versioned(
    url: &str,
    token: Option<&str>,
    body: Value,
    protocol_version: &str,
) -> (u16, Value) {
    let mut req = client().post(url).json(&body);
    if let Some(t) = token {
        req = req.bearer_auth(t);
    }
    if let Some(method) = body.get("method").and_then(Value::as_str) {
        req = req.header("Mcp-Method", method);
        if method == "tools/call" {
            if let Some(name) = body.pointer("/params/name").and_then(Value::as_str) {
                req = req.header("Mcp-Name", name);
            }
        }
    }
    req = req
        .header("MCP-Protocol-Version", protocol_version)
        .header("Accept", "application/json, text/event-stream");
    let resp = req.send().await.expect("send");
    let status = resp.status().as_u16();
    let text = resp.text().await.expect("body");
    // json_response mode answers plain JSON; SSE framing is handled
    // by taking the first data: line if it ever appears.
    let parsed = serde_json::from_str::<Value>(&text).unwrap_or_else(|_| {
        let data = text
            .lines()
            .find_map(|l| l.strip_prefix("data:"))
            .unwrap_or("{}");
        serde_json::from_str(data).unwrap_or(Value::Null)
    });
    (status, parsed)
}

#[tokio::test]
async fn discover_and_tool_call_with_token() {
    let url = spawn_server().await;
    let (status, body) = post(
        &url,
        Some(TOKEN),
        json!({"jsonrpc": "2.0", "id": 1, "method": "server/discover",
               "params": {"_meta": modern_meta()}}),
    )
    .await;
    assert_eq!(status, 200, "discover status: {body}");
    assert_eq!(
        body.pointer("/result/supportedVersions"),
        Some(&json!(["2026-07-28"])),
        "modern era only: {body}"
    );

    let (status, body) = post(
        &url,
        Some(TOKEN),
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call",
               "params": {"_meta": modern_meta(), "name": "app_status", "arguments": {}}}),
    )
    .await;
    assert_eq!(status, 200, "app_status status: {body}");
    let text = body
        .pointer("/result/content/0/text")
        .and_then(Value::as_str)
        .expect("status payload");
    let status_json: Value = serde_json::from_str(text).expect("status json");
    assert_eq!(status_json["server_name"], json!("ontrack-mcp"));
    assert_eq!(status_json["protocol_versions"], json!(["2026-07-28"]));
}

#[tokio::test]
async fn missing_and_wrong_tokens_get_401() {
    let url = spawn_server().await;
    let frame = json!({"jsonrpc": "2.0", "id": 1, "method": "server/discover",
                        "params": {"_meta": modern_meta()}});
    let (status, _) = post(&url, None, frame.clone()).await;
    assert_eq!(status, 401, "no token must be refused");
    let (status, _) = post(&url, Some("qa-token-0123456789abcdeX"), frame).await;
    assert_eq!(status, 401, "wrong token must be refused");
}

#[tokio::test]
async fn request_without_modern_meta_is_rejected() {
    let url = spawn_server().await;
    // A tools/call with no per-request _meta at all: the stateless
    // metadata requirement rejects it before dispatch.
    let (status, body) = post(
        &url,
        Some(TOKEN),
        json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call",
               "params": {"name": "app_status", "arguments": {}}}),
    )
    .await;
    assert!(
        status >= 400 || body.get("error").is_some(),
        "metadata-less request must not succeed: status={status} body={body}"
    );
    assert!(
        body.pointer("/result").is_none(),
        "no result may be produced: {body}"
    );
}

#[tokio::test]
async fn legacy_initialize_never_succeeds() {
    let url = spawn_server().await;
    // A legacy client that speaks the header discipline but asks
    // for a legacy version reaches version negotiation and draws
    // the designed modern-only refusal: -32022 with the supported
    // set named in the error data.
    let (status, body) = post_versioned(
        &url,
        Some(TOKEN),
        json!({"jsonrpc": "2.0", "id": 4, "method": "initialize",
               "params": {"protocolVersion": "2025-06-18", "capabilities": {},
                          "clientInfo": {"name": "legacy-client", "version": "1.0"}}}),
        "2025-06-18",
    )
    .await;
    assert!(
        body.get("error").is_some() || status >= 400,
        "legacy initialize must fail: status={status} body={body}"
    );
    assert_eq!(
        body.pointer("/error/code").and_then(Value::as_i64),
        Some(-32022),
        "expected UNSUPPORTED_PROTOCOL_VERSION (-32022): {body}"
    );
}
