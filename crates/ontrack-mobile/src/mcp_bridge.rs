//! In-process MCP bridge (feature `mcp`).
//!
//! Starts the `ontrack-mcp` server (rmcp, modern era 2026-07-28
//! only) inside the app process on a loopback Streamable HTTP
//! endpoint with bearer-token auth — the on-device path, since
//! Android apps cannot spawn sidecar binaries. The Kotlin QA layer
//! (`ai.qompass.ontrack.mcp.McpBridge`, mcpQa flavor only) reaches
//! this through the JNI exports at the bottom of this file.
//!
//! Posture: the feature is off by default, so the store/release
//! cdylib contains no MCP surface at all. When the feature is on,
//! the server binds loopback only, on an ephemeral port, and
//! requires the operator-supplied token.

use std::sync::Mutex;
use std::thread::JoinHandle;

use anyhow::{anyhow, Result};
use tokio_util::sync::CancellationToken;

struct Running {
    port: u16,
    cancel: CancellationToken,
    join: JoinHandle<()>,
}

static RUNNING: Mutex<Option<Running>> = Mutex::new(None);

/// Start the in-process MCP server on an ephemeral loopback port.
///
/// Idempotent: if the server is already running, returns its port.
/// The token is validated (minimum length) before anything binds.
///
/// # Errors
/// Returns an error for an invalid token or a failed bind.
pub fn start(token: &str) -> Result<u16> {
    ontrack_mcp::auth::validate_token(token)?;
    let mut guard = RUNNING
        .lock()
        .map_err(|_| anyhow!("mcp bridge lock poisoned"))?;
    if let Some(running) = &*guard {
        return Ok(running.port);
    }

    let cancel = CancellationToken::new();
    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<u16>>();
    let token_owned = token.to_string();
    let serve_cancel = cancel.clone();
    let join = std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build();
        let runtime = match runtime {
            Ok(rt) => rt,
            Err(e) => {
                let _ = ready_tx.send(Err(anyhow!("tokio runtime: {e}")));
                return;
            }
        };
        runtime.block_on(async move {
            let listener = match tokio::net::TcpListener::bind("127.0.0.1:0").await {
                Ok(l) => l,
                Err(e) => {
                    let _ = ready_tx.send(Err(anyhow!("mcp bind: {e}")));
                    return;
                }
            };
            let port = listener.local_addr().map(|a| a.port()).unwrap_or(0);
            let _ = ready_tx.send(Ok(port));
            if let Err(e) =
                ontrack_mcp::http::serve_http(listener, &token_owned, serve_cancel).await
            {
                log::error!("ontrack mcp server exited with error: {e}");
            }
        });
    });

    let port = ready_rx
        .recv()
        .map_err(|_| anyhow!("mcp server thread died during startup"))??;
    *guard = Some(Running { port, cancel, join });
    log::info!("ontrack mcp server listening on 127.0.0.1:{port}");
    Ok(port)
}

/// Stop the in-process MCP server, if running.
///
/// # Errors
/// Returns an error if the bridge lock is poisoned.
pub fn stop() -> Result<()> {
    let mut guard = RUNNING
        .lock()
        .map_err(|_| anyhow!("mcp bridge lock poisoned"))?;
    if let Some(running) = guard.take() {
        running.cancel.cancel();
        let _ = running.join.join();
    }
    Ok(())
}

/// The port the in-process MCP server is listening on, if running.
#[must_use]
pub fn running_port() -> Option<u16> {
    RUNNING.lock().ok().and_then(|g| g.as_ref().map(|r| r.port))
}

/// JNI surface for `ai.qompass.ontrack.mcp.McpBridge` (Kotlin,
/// mcpQa flavor). Return convention: port number on success, -1 on
/// failure; stop returns 0.
#[cfg(target_os = "android")]
mod jni_bridge {
    use jni::objects::{JClass, JString};
    use jni::sys::jint;
    use jni::JNIEnv;

    #[no_mangle]
    pub extern "system" fn Java_ai_qompass_ontrack_mcp_McpBridge_nativeStartMcp(
        mut env: JNIEnv,
        _class: JClass,
        token: JString,
    ) -> jint {
        let token = match env.get_string(&token) {
            Ok(s) => s.to_str().map(str::to_owned).unwrap_or_default(),
            Err(e) => {
                log::error!("mcp jni: could not read token: {e}");
                return -1;
            }
        };
        match super::start(&token) {
            Ok(port) => jint::from(port),
            Err(e) => {
                log::error!("mcp jni: start failed: {e}");
                -1
            }
        }
    }

    #[no_mangle]
    pub extern "system" fn Java_ai_qompass_ontrack_mcp_McpBridge_nativeStopMcp(
        _env: JNIEnv,
        _class: JClass,
    ) -> jint {
        match super::stop() {
            Ok(()) => 0,
            Err(e) => {
                log::error!("mcp jni: stop failed: {e}");
                -1
            }
        }
    }

    #[no_mangle]
    pub extern "system" fn Java_ai_qompass_ontrack_mcp_McpBridge_nativeRunningPort(
        _env: JNIEnv,
        _class: JClass,
    ) -> jint {
        super::running_port().map_or(-1, jint::from)
    }
}
