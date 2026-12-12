//! `ontrack-mcp` binary — the desktop / QA entry point for the
//! OnTrack MCP server.
//!
//! Modes:
//! - `ontrack-mcp serve-stdio` — MCP over stdio (default). Stdout is
//!   the wire; logging goes to stderr only.
//! - `ontrack-mcp serve-http [--addr 127.0.0.1:7321]` — loopback
//!   Streamable HTTP with bearer-token auth. The token is read from
//!   the `ONTRACK_MCP_TOKEN` environment variable and is required.
//!   Non-loopback binds are refused.

use std::net::SocketAddr;

use anyhow::{anyhow, Result};
use tokio_util::sync::CancellationToken;

const DEFAULT_HTTP_ADDR: &str = "127.0.0.1:7321";

fn usage() -> &'static str {
    "usage: ontrack-mcp [serve-stdio | serve-http [--addr <ip:port>]]"
}

#[tokio::main]
async fn main() -> Result<()> {
    // stderr only: stdout is the stdio MCP wire in serve-stdio mode.
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"))
        .target(env_logger::Target::Stderr)
        .init();

    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        None | Some("serve-stdio") => ontrack_mcp::serve_stdio().await,
        Some("serve-http") => serve_http(&args[1..]).await,
        Some("--version") | Some("version") => {
            println!("ontrack-mcp {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Some(other) => Err(anyhow!("unknown mode {other:?}\n{}", usage())),
    }
}

async fn serve_http(args: &[String]) -> Result<()> {
    let mut addr: SocketAddr = DEFAULT_HTTP_ADDR.parse().expect("static addr parses");
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--addr" => {
                let value = args
                    .get(i + 1)
                    .ok_or_else(|| anyhow!("--addr requires a value"))?;
                addr = value
                    .parse()
                    .map_err(|e| anyhow!("invalid --addr {value:?}: {e}"))?;
                i += 2;
            }
            other => return Err(anyhow!("unknown argument {other:?}\n{}", usage())),
        }
    }
    let token = std::env::var("ONTRACK_MCP_TOKEN").map_err(|_| {
        anyhow!("ONTRACK_MCP_TOKEN is not set; the HTTP transport requires a bearer token")
    })?;
    ontrack_mcp::auth::validate_token(&token)?;
    log::info!("ontrack-mcp serving MCP (2026-07-28 only) on http://{addr}/mcp");
    ontrack_mcp::http::bind_and_serve_http(addr, &token, CancellationToken::new()).await
}
