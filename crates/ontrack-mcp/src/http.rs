//! Loopback Streamable HTTP transport with bearer-token auth.
//!
//! This is the on-device path: `ontrack-mobile`'s MCP bridge starts
//! this server in-process on Android (and the desktop binary exposes
//! it for QA). Posture, all non-negotiable:
//!
//! - **Loopback only.** Binding a non-loopback address is refused.
//! - **Token required.** Every request must carry
//!   `Authorization: Bearer <token>`; the token comes from the
//!   operator (env `ONTRACK_MCP_TOKEN` / the JNI bridge argument)
//!   and is length-validated at startup.
//! - **Stateless modern only.** The rmcp config disables legacy
//!   sessions and requires per-request protocol metadata
//!   (`MCP-Protocol-Version` header + `_meta`), so a legacy-era
//!   client's ordinary requests are rejected by the transport
//!   before dispatch. Host validation stays at rmcp's loopback
//!   defaults (DNS-rebinding protection).

use std::net::SocketAddr;
use std::sync::Arc;

use anyhow::{anyhow, Result};
use axum::{
    extract::State,
    http::{header::AUTHORIZATION, HeaderMap, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    Router,
};
use rmcp::transport::{
    streamable_http_server::{session::local::LocalSessionManager, StreamableHttpService},
    StreamableHttpServerConfig,
};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

use crate::{auth, OnTrackMcp};

/// The rmcp server config for the modern-only posture.
fn modern_only_config(cancellation_token: CancellationToken) -> StreamableHttpServerConfig {
    StreamableHttpServerConfig::default()
        // 2026-07-28 requests are stateless regardless (SEP-2567);
        // disabling legacy sessions makes every request take the
        // stateless path.
        .with_legacy_session_mode(false)
        // Require MCP-Protocol-Version + per-request _meta on
        // stateless requests; legacy clients, which never attach
        // them, are rejected by design.
        .with_stateless_protocol_metadata_required(true)
        .with_json_response(true)
        .with_cancellation_token(cancellation_token)
}

async fn require_token(
    State(expected): State<Arc<str>>,
    headers: HeaderMap,
    request: axum::extract::Request,
    next: Next,
) -> Response {
    let presented = headers
        .get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "));
    match presented {
        Some(token) if auth::token_matches(token, &expected) => next.run(request).await,
        _ => (
            StatusCode::UNAUTHORIZED,
            [(axum::http::header::WWW_AUTHENTICATE, "Bearer")],
            "unauthorized: a valid bearer token is required",
        )
            .into_response(),
    }
}

/// Build the axum router serving the MCP endpoint at `/mcp`.
///
/// # Errors
/// Returns an error if the token fails startup validation.
pub fn router(token: &str, cancellation_token: CancellationToken) -> Result<Router> {
    auth::validate_token(token)?;
    let service = StreamableHttpService::new(
        || Ok(OnTrackMcp::new()),
        LocalSessionManager::default().into(),
        modern_only_config(cancellation_token),
    );
    let expected: Arc<str> = Arc::from(token);
    Ok(Router::new()
        .nest_service("/mcp", service)
        .layer(middleware::from_fn_with_state(expected, require_token)))
}

/// Serve the MCP endpoint on an already-bound loopback listener
/// until `cancellation_token` is cancelled.
///
/// The caller binds the listener, so the caller owns the address
/// (including ephemeral-port discovery for the in-process bridge).
///
/// # Errors
/// Returns an error if the bind address is not loopback, the token
/// is invalid, or the HTTP server fails.
pub async fn serve_http(
    listener: TcpListener,
    token: &str,
    cancellation_token: CancellationToken,
) -> Result<()> {
    let addr = listener.local_addr()?;
    if !addr.ip().is_loopback() {
        return Err(anyhow!(
            "refusing to serve the MCP endpoint on non-loopback address {addr}"
        ));
    }
    let app = router(token, cancellation_token.clone())?;
    axum::serve(listener, app)
        .with_graceful_shutdown(async move { cancellation_token.cancelled_owned().await })
        .await?;
    Ok(())
}

/// Bind a loopback address and serve until cancelled.
///
/// # Errors
/// See [`serve_http`].
pub async fn bind_and_serve_http(
    addr: SocketAddr,
    token: &str,
    cancellation_token: CancellationToken,
) -> Result<()> {
    if !addr.ip().is_loopback() {
        return Err(anyhow!(
            "refusing to bind the MCP endpoint on non-loopback address {addr}"
        ));
    }
    let listener = TcpListener::bind(addr).await?;
    serve_http(listener, token, cancellation_token).await
}
