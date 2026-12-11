//! MCP Apps surface (SEP-1865) for ontrack-mcp: one `ui://`
//! resource, the server status board, rendered from a live
//! `app_status` snapshot.
//!
//! Pattern of record (fleet Apps rollout, gunsmith pilot): the
//! server advertises the `io.modelcontextprotocol/ui` extension,
//! the backing tool (`app_status`) carries `_meta.ui.resourceUri`,
//! and the resource carries the Apps `_meta` — an all-empty CSP and
//! empty permissions — identically in `resources/list` and in the
//! `resources/read` content item.
//!
//! Structural degradation: the tool result is the product and the
//! page is an enhancement. The handler never branches on whether
//! the client negotiated the extension, so the `app_status` text is
//! byte-identical either way (proven in `tests/apps.rs`).
//!
//! Render bound: rendering touches only the server's in-memory
//! settings snapshot — no network, no filesystem, no geocoder or
//! solver calls. The page's data is a point-in-time snapshot; the
//! embedded bridge script only enhances it with live tool results
//! when a host forwards them, and the page stands without it.

use rmcp::model::{ExtensionCapabilities, JsonObject, MetaObject, Resource};
use serde_json::{json, Value};

/// The MCP Apps extension identifier (SEP-1865).
pub const APPS_EXTENSION_ID: &str = "io.modelcontextprotocol/ui";

/// The only MIME type this surface serves.
pub const APPS_MIME_TYPE: &str = "text/html;profile=mcp-app";

/// The one surface this server publishes.
pub const STATUS_BOARD_URI: &str = "ui://ontrack-mcp/status-board";

/// The extension advertisement for `server/discover`: the Apps
/// extension, offering exactly the one MIME type served here.
#[must_use]
pub fn extension_capabilities() -> ExtensionCapabilities {
    let mut settings = JsonObject::new();
    settings.insert("mimeTypes".to_string(), json!([APPS_MIME_TYPE]));
    let mut extensions = ExtensionCapabilities::new();
    extensions.insert(APPS_EXTENSION_ID.to_string(), settings);
    extensions
}

/// The `_meta` carried by the resource in `resources/list` and by
/// the content item in `resources/read`: the Apps UI metadata with
/// an all-empty CSP (the page loads nothing external) and no
/// requested permissions.
#[must_use]
pub fn resource_meta() -> MetaObject {
    let mut csp = JsonObject::new();
    for key in [
        "connectDomains",
        "resourceDomains",
        "frameDomains",
        "baseUriDomains",
    ] {
        csp.insert(key.to_string(), json!([]));
    }
    let mut ui = JsonObject::new();
    ui.insert("csp".to_string(), Value::Object(csp));
    ui.insert("permissions".to_string(), json!({}));
    let mut meta = JsonObject::new();
    meta.insert("ui".to_string(), Value::Object(ui));
    MetaObject(meta)
}

/// The `_meta` on the `app_status` tool definition, linking the
/// tool to the surface that renders its result.
#[must_use]
pub fn tool_ui_meta() -> MetaObject {
    let mut ui = JsonObject::new();
    ui.insert("resourceUri".to_string(), json!(STATUS_BOARD_URI));
    let mut meta = JsonObject::new();
    meta.insert("ui".to_string(), Value::Object(ui));
    MetaObject(meta)
}

/// The status-board resource as `resources/list` serves it.
#[must_use]
pub fn status_board_resource() -> Resource {
    Resource::new(STATUS_BOARD_URI, "status-board")
        .with_title("OnTrack server status board")
        .with_description(
            "Live app_status snapshot: versions, protocol versions, \
             tool inventory, and the non-secret settings summary.",
        )
        .with_mime_type(APPS_MIME_TYPE)
        .with_meta(resource_meta())
}

/// Serialize the snapshot for embedding in the page. Every `<` is
/// escaped to the JSON unicode escape for `<`, so snapshot data can never close the
/// embedding `<script>` block or open a new one: the rendered page
/// contains exactly the template's own two literal `</script>`
/// strings, whatever the data holds.
fn embed_payload(snapshot: &Value) -> String {
    serde_json::to_string(snapshot)
        .unwrap_or_else(|_| "null".to_string())
        .replace('<', "\\u003c")
}

/// Render the status-board page with `snapshot` (an `app_status`
/// result) embedded as its data.
#[must_use]
pub fn render_status_board(snapshot: &Value) -> String {
    PAGE.replace("__PAYLOAD__", &embed_payload(snapshot))
}

const PAGE: &str = r##"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>OnTrack — server status board</title>
<style>
  :root { color-scheme: light dark; }
  body { font-family: system-ui, sans-serif; margin: 1rem; }
  h1 { font-size: 1.1rem; margin: 0 0 .25rem; }
  .sub { opacity: .75; margin-bottom: 1rem; }
  table { border-collapse: collapse; margin-bottom: 1rem; }
  th, td { text-align: left; padding: .2rem .8rem .2rem 0; vertical-align: top; }
  th { opacity: .7; font-weight: 600; }
  .tools { display: flex; flex-wrap: wrap; gap: .4rem; }
  .tool { border: 1px solid currentColor; border-radius: 1rem; padding: .1rem .6rem; font-family: ui-monospace, monospace; font-size: .85rem; }
</style>
</head>
<body>
<main id="board"><p>Loading status…</p></main>
<script type="application/json" id="ontrack-status">__PAYLOAD__</script>
<script>
"use strict";
function esc(s) { return String(s); }
function render(data) {
  var board = document.getElementById("board");
  while (board.firstChild) board.removeChild(board.firstChild);
  var h = document.createElement("h1");
  h.textContent = data.app + " — server status";
  board.appendChild(h);
  var sub = document.createElement("div");
  sub.className = "sub";
  sub.textContent = data.server_name + " " + data.server_version +
    " · protocol " + (data.protocol_versions || []).join(", ");
  board.appendChild(sub);
  var s = data.settings || {};
  var rows = [
    ["OSRM base URL", s.osrm_base_url],
    ["Google Maps key configured", String(!!s.google_maps_api_key_configured)],
    ["ArcGIS item configured", String(!!s.arcgis_item_id_configured)],
    ["Whisper model", s.whisper_model]
  ];
  var table = document.createElement("table");
  rows.forEach(function (r) {
    var tr = document.createElement("tr");
    var th = document.createElement("th"); th.textContent = r[0];
    var td = document.createElement("td"); td.textContent = esc(r[1]);
    tr.appendChild(th); tr.appendChild(td); table.appendChild(tr);
  });
  board.appendChild(table);
  var wrap = document.createElement("div"); wrap.className = "tools";
  (data.tools || []).forEach(function (name) {
    var chip = document.createElement("span");
    chip.className = "tool"; chip.textContent = name;
    wrap.appendChild(chip);
  });
  board.appendChild(wrap);
}
var snapshot = JSON.parse(document.getElementById("ontrack-status").textContent);
render(snapshot);
// MCP Apps bridge (enhancement only): if a host forwards a live
// app_status tool result, re-render from it. Without a host the
// embedded snapshot above stands on its own.
window.addEventListener("message", function (event) {
  var msg = event.data;
  if (!msg || msg.jsonrpc !== "2.0") return;
  if (msg.method === "ui/notifications/tool-result" && msg.params) {
    var sc = msg.params.structuredContent;
    if (!sc && msg.params.content && msg.params.content[0]) {
      try { sc = JSON.parse(msg.params.content[0].text); } catch (e) { sc = null; }
    }
    if (sc) render(sc);
  }
});
try {
  window.parent.postMessage({
    jsonrpc: "2.0", id: 1, method: "ui/initialize",
    params: {
      appInfo: { name: "ontrack-mcp status board", version: snapshot.server_version || "0" },
      appCapabilities: {},
      protocolVersion: "2026-01-26"
    }
  }, "*");
} catch (e) { /* no host frame: the snapshot stands */ }
</script>
</body>
</html>
"##;

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture_snapshot() -> Value {
        json!({
            "app": "OnTrack",
            "server_name": "ontrack-mcp",
            "server_version": "0.2.0",
            "protocol_versions": ["2026-07-28"],
            "tools": ["app_status", "optimize_route"],
            "settings": {
                "osrm_base_url": "https://router.example.test",
                "google_maps_api_key_configured": true,
                "arcgis_item_id_configured": false,
                "whisper_model": "base.en"
            }
        })
    }

    #[test]
    fn render_carries_the_snapshot_values() {
        let page = render_status_board(&fixture_snapshot());
        assert!(page.contains("\"server_version\":\"0.2.0\""), "{page}");
        assert!(page.contains("router.example.test"), "{page}");
        assert!(page.contains("optimize_route"), "{page}");
        assert!(page.contains("id=\"ontrack-status\""), "{page}");
    }

    #[test]
    fn payload_embedding_neutralizes_script_breakout() {
        let hostile = json!({"app": "</script><script>alert(1)</script>"});
        let page = render_status_board(&hostile);
        assert_eq!(
            page.matches("</script>").count(),
            2,
            "only the template's own two script closers may appear: {page}"
        );
        assert!(page.contains("\\u003c/script>"), "{page}");
    }

    #[test]
    fn resource_and_tool_meta_match_the_pattern() {
        let resource = status_board_resource();
        assert_eq!(resource.uri, STATUS_BOARD_URI);
        assert_eq!(resource.mime_type.as_deref(), Some(APPS_MIME_TYPE));
        let meta = resource.meta.expect("resource carries meta");
        assert_eq!(
            meta.0["ui"]["csp"]["connectDomains"],
            json!([]),
            "CSP must be all-empty"
        );
        assert_eq!(meta.0["ui"]["permissions"], json!({}));
        let tool_meta = tool_ui_meta();
        assert_eq!(tool_meta.0["ui"]["resourceUri"], json!(STATUS_BOARD_URI));
        let caps = extension_capabilities();
        assert_eq!(
            caps[APPS_EXTENSION_ID]["mimeTypes"],
            json!([APPS_MIME_TYPE])
        );
    }
}
