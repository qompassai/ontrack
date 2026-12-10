//! Wire-level conformance tests: the built `ontrack-mcp` binary is
//! driven over stdio with raw JSON-RPC frames, exactly as a foreign
//! client sees it. Split roughly half validation / half adversarial:
//!
//! Validation — modern discover-first contact, the tool inventory,
//! and a deterministic end-to-end route optimization checked against
//! `ontrack-core` recomputed independently in the test.
//! Adversarial — a legacy-era `initialize` refused with -32022,
//! invalid arguments refused as typed errors (never panics), an
//! unknown tool refused, and a malformed frame dropped by the
//! transport while the server keeps serving.

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::time::Duration;

use serde_json::{json, Value};

const TIMEOUT: Duration = Duration::from_secs(60);

fn modern_meta() -> Value {
    json!({
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientInfo": {"name": "ontrack-wire-test", "version": "2.0.0"},
        "io.modelcontextprotocol/clientCapabilities": {}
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

fn fixture_stops() -> Value {
    json!([
        {"address": "Depot", "lat": 0.0, "lng": 0.0},
        {"address": "North", "lat": 1.0, "lng": 0.0},
        {"address": "East", "lat": 0.0, "lng": 1.0},
        {"address": "Corner", "lat": 1.0, "lng": 1.0}
    ])
}

fn structured(result: &Value) -> Value {
    if let Some(sc) = result.get("structuredContent") {
        return sc.clone();
    }
    let text = result
        .pointer("/content/0/text")
        .and_then(Value::as_str)
        .expect("tool result carries text content");
    serde_json::from_str(text).expect("text content is JSON")
}

#[test]
fn discover_advertises_modern_era_only() {
    let mut wire = Wire::spawn();
    let resp = wire.rpc("server/discover", json!({"_meta": modern_meta()}));
    let result = resp
        .get("result")
        .unwrap_or_else(|| panic!("discover failed: {resp}"));
    assert_eq!(
        result.get("supportedVersions"),
        Some(&json!(["2026-07-28"])),
        "server must advertise exactly the modern era: {result}"
    );
}

#[test]
fn tools_list_matches_the_inventory() {
    let mut wire = Wire::spawn();
    let resp = wire.rpc("tools/list", json!({"_meta": modern_meta()}));
    let tools = resp
        .pointer("/result/tools")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("tools/list failed: {resp}"));
    let names: Vec<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
    assert_eq!(names, ontrack_mcp::TOOL_NAMES);
    for tool in tools {
        assert!(
            tool.get("inputSchema").is_some(),
            "tool {} lacks an input schema",
            tool["name"]
        );
    }
}

#[test]
fn optimize_route_is_deterministic_and_verifiable() {
    let mut wire = Wire::spawn();
    let params = json!({
        "_meta": modern_meta(),
        "name": "optimize_route",
        "arguments": {"stops": fixture_stops(), "backend": "haversine"}
    });
    let first = wire.rpc("tools/call", params.clone());
    let second = wire.rpc("tools/call", params);
    let a = structured(first.pointer("/result").expect("first call ok"));
    let b = structured(second.pointer("/result").expect("second call ok"));
    assert_eq!(a, b, "same inputs must produce identical outputs");

    let indices: Vec<usize> = a["ordered_indices"]
        .as_array()
        .expect("indices")
        .iter()
        .map(|v| v.as_u64().expect("index") as usize)
        .collect();
    assert_eq!(indices.first(), Some(&0), "route starts at the depot");
    let mut sorted = indices.clone();
    sorted.sort_unstable();
    assert_eq!(sorted, vec![0, 1, 2, 3], "route visits every stop once");

    // Independent verification: rebuild the matrix with ontrack-core
    // and re-sum the legs.
    let locations: Vec<ontrack_core::geocoder::Location> = [
        ("Depot", 0.0, 0.0),
        ("North", 1.0, 0.0),
        ("East", 0.0, 1.0),
        ("Corner", 1.0, 1.0),
    ]
    .iter()
    .map(|(a, lat, lng)| ontrack_core::geocoder::Location {
        address: (*a).to_string(),
        lat: Some(*lat),
        lng: Some(*lng),
    })
    .collect();
    let matrix = ontrack_core::matrix::build_distance_matrix(
        &locations,
        ontrack_core::matrix::Backend::Haversine,
        None,
        None,
    )
    .expect("matrix");
    // ontrack-core's route_cost sums consecutive legs (windows);
    // verify the server's total against that exact recomputation.
    let mut expected = 0.0;
    for w in indices.windows(2) {
        expected += matrix[w[0]][w[1]];
    }
    let total = a["total_cost"].as_f64().expect("total_cost");
    assert!(
        (total - expected).abs() < 1e-6,
        "server total {total} != recomputed {expected}"
    );
    assert_eq!(a["cost_unit"], json!("meters"));
}

#[test]
fn legacy_initialize_is_refused_with_unsupported_protocol_version() {
    let mut wire = Wire::spawn();
    let resp = wire.rpc(
        "initialize",
        json!({
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {"name": "legacy-client", "version": "1.0"}
        }),
    );
    let error = resp
        .get("error")
        .unwrap_or_else(|| panic!("legacy initialize must not succeed: {resp}"));
    assert_eq!(
        error.get("code").and_then(Value::as_i64),
        Some(-32022),
        "expected UNSUPPORTED_PROTOCOL_VERSION (-32022): {error}"
    );
}

#[test]
fn invalid_arguments_are_typed_errors_not_panics() {
    let mut wire = Wire::spawn();
    let resp = wire.rpc(
        "tools/call",
        json!({
            "_meta": modern_meta(),
            "name": "optimize_route",
            "arguments": {"stops": [{"address": "Nowhere", "lat": 999.0, "lng": 0.0}]}
        }),
    );
    assert!(
        resp.get("error").is_some(),
        "out-of-range latitude must be refused: {resp}"
    );
    // The server is still alive and correct afterwards.
    let resp = wire.rpc("server/discover", json!({"_meta": modern_meta()}));
    assert!(resp.get("result").is_some());
}

#[test]
fn unknown_tool_is_refused() {
    let mut wire = Wire::spawn();
    let resp = wire.rpc(
        "tools/call",
        json!({"_meta": modern_meta(), "name": "drop_all_tables", "arguments": {}}),
    );
    assert!(
        resp.get("error").is_some() || resp.pointer("/result/isError") == Some(&json!(true)),
        "unknown tool must be refused: {resp}"
    );
}

#[test]
fn malformed_frame_is_dropped_and_server_survives() {
    // Measured rmcp 3.8 stdio behavior: an unparseable line draws
    // no response frame at all (it is dropped by the transport);
    // the invariant that matters is that the server neither crashes
    // nor wedges — the next valid request is answered normally.
    let mut wire = Wire::spawn();
    wire.send_raw("{this is not json");
    let stray = wire.lines.recv_timeout(Duration::from_secs(2));
    assert!(
        stray.is_err(),
        "malformed frame must not produce a response: {stray:?}"
    );
    let resp = wire.rpc("server/discover", json!({"_meta": modern_meta()}));
    assert!(
        resp.get("result").is_some(),
        "server survives bad frames: {resp}"
    );
}
