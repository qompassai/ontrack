//! OnTrack MCP server — rmcp, modern era only.
//!
//! This crate exposes the real `ontrack-core` route-optimization
//! workflows (the same pipeline the app's controller drives:
//! parse → geocode → distance matrix → TSP solve → export) as MCP
//! tools, so agents can drive the app deterministically and verify
//! outputs byte-for-byte.
//!
//! Protocol posture (D-113/D-118, fleet standard):
//! - rmcp 3.8.0, exactly one advertised protocol version:
//!   **2026-07-28**. `supported_protocol_versions` is narrowed to
//!   that single version, so `server/discover` advertises only it
//!   and a legacy `initialize` is refused with
//!   `UNSUPPORTED_PROTOCOL_VERSION` (-32022) — the designed
//!   modern-only refusal, not a fallback.
//! - No legacy-era support anywhere in this crate.
//!
//! Transports: stdio (desktop agent harness / QA gate) and Streamable
//! HTTP on loopback with a bearer token (on-device bridge; see
//! [`http`]). The HTTP transport additionally requires per-request
//! protocol metadata (stateless modern requests only).

pub mod app;
pub mod auth;
pub mod http;

use std::borrow::Cow;
use std::path::Path;
use std::sync::Arc;

use anyhow::Result;
use rmcp::{
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    model::{
        ListResourcesResult, PaginatedRequestParams, ProtocolVersion, ReadResourceRequestParams,
        ReadResourceResponse, ServerCapabilities, ServerConfig,
    },
    schemars,
    service::RequestContext,
    tool, tool_handler, tool_router, ErrorData, RoleServer, ServerHandler, ServiceExt,
};
use serde::{Deserialize, Serialize};

use ontrack_core::config::Settings;
use ontrack_core::geocoder::Location;
use ontrack_core::matrix::Backend;
use ontrack_core::solver::SolverConfig;

/// The one protocol version this server offers.
pub const PROTOCOL_VERSION: ProtocolVersion = ProtocolVersion::V_2026_07_28;

/// Bounded work: largest stop set the matrix/solver tools accept.
/// The solver is O(n² · passes); 64 stops keeps a call well under a
/// second on device while covering any real field route.
pub const MAX_STOPS: usize = 64;

/// Tool names, in `tools/list` order (rmcp's router serves them
/// alphabetically). Kept in one place so `app_status` and the QA
/// gate assert against the same list.
pub const TOOL_NAMES: [&str; 6] = [
    "app_status",
    "distance_matrix",
    "export_route_csv",
    "geocode_stops",
    "optimize_route",
    "parse_stop_file",
];

fn invalid(message: impl Into<String>) -> ErrorData {
    ErrorData::invalid_params(message.into(), None)
}

fn internal(message: impl Into<String>) -> ErrorData {
    ErrorData::internal_error(message.into(), None)
}

// ---------------------------------------------------------------------------
// Tool inputs / outputs
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct ParseStopFileRequest {
    /// Path of a stop-list file (CSV or spreadsheet) readable by
    /// `ontrack_core::parser::parse_addresses`.
    pub path: String,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct ParseStopFileResult {
    pub count: usize,
    pub addresses: Vec<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct GeocodeStopsRequest {
    /// Addresses to resolve to coordinates (Nominatim by default,
    /// Google when `use_google` is set and a key is configured).
    pub addresses: Vec<String>,
    /// Use the Google geocoder instead of Nominatim.
    #[serde(default)]
    pub use_google: bool,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct GeocodedStop {
    pub address: String,
    pub lat: Option<f64>,
    pub lng: Option<f64>,
    pub resolved: bool,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct GeocodeStopsResult {
    pub resolved_count: usize,
    pub stops: Vec<GeocodedStop>,
}

/// A stop with resolved WGS84 coordinates.
#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
pub struct StopInput {
    pub address: String,
    pub lat: f64,
    pub lng: f64,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct DistanceMatrixRequest {
    pub stops: Vec<StopInput>,
    /// Matrix backend: "haversine" (offline, deterministic),
    /// "osrm", or "google". Defaults to "haversine".
    #[serde(default)]
    pub backend: Option<String>,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct DistanceMatrixResult {
    pub backend: String,
    /// "meters" for haversine (the core's great-circle distance),
    /// "seconds" for the routed backends (durations).
    pub unit: String,
    pub size: usize,
    pub matrix: Vec<Vec<f64>>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct OptimizeRouteRequest {
    pub stops: Vec<StopInput>,
    /// Matrix backend: "haversine" (default), "osrm", or "google".
    #[serde(default)]
    pub backend: Option<String>,
    /// Open route (do not return to the depot) — the app's
    /// field-route mode. Defaults to false (closed tour).
    #[serde(default)]
    pub open: bool,
    /// Index of the depot (start) stop. Defaults to 0.
    #[serde(default)]
    pub depot_index: Option<usize>,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct RouteLeg {
    pub from_index: usize,
    pub to_index: usize,
    pub cost: f64,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct OptimizeRouteResult {
    pub ordered_addresses: Vec<String>,
    pub ordered_indices: Vec<usize>,
    pub total_cost: f64,
    pub cost_unit: String,
    pub matrix_backend: String,
    pub solver_backend: String,
    pub dropped_nodes: Vec<usize>,
    pub legs: Vec<RouteLeg>,
    pub maps_url: String,
    pub maps_urls_chunked: Vec<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct ExportRouteCsvRequest {
    /// Stop addresses in route order.
    pub ordered_addresses: Vec<String>,
    /// Destination path. The file must not already exist — export
    /// never overwrites.
    pub output_path: String,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct ExportRouteCsvResult {
    pub output_path: String,
    pub bytes_written: u64,
    pub rows: usize,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct SettingsSummary {
    pub osrm_base_url: String,
    pub google_maps_api_key_configured: bool,
    pub arcgis_item_id_configured: bool,
    pub whisper_model: String,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct AppStatusResult {
    pub app: String,
    pub server_name: String,
    pub server_version: String,
    pub protocol_versions: Vec<String>,
    pub tools: Vec<String>,
    pub settings: SettingsSummary,
}

// ---------------------------------------------------------------------------
// Validation helpers
// ---------------------------------------------------------------------------

fn validate_stops(stops: &[StopInput]) -> Result<Vec<Location>, ErrorData> {
    if stops.is_empty() {
        return Err(invalid("stops must not be empty"));
    }
    if stops.len() > MAX_STOPS {
        return Err(invalid(format!(
            "stops exceeds the {MAX_STOPS}-stop bound (got {})",
            stops.len()
        )));
    }
    let mut out = Vec::with_capacity(stops.len());
    for (i, s) in stops.iter().enumerate() {
        if s.address.trim().is_empty() {
            return Err(invalid(format!("stop {i}: address must not be empty")));
        }
        if !s.lat.is_finite() || !(-90.0..=90.0).contains(&s.lat) {
            return Err(invalid(format!(
                "stop {i}: lat {} is not a valid WGS84 latitude",
                s.lat
            )));
        }
        if !s.lng.is_finite() || !(-180.0..=180.0).contains(&s.lng) {
            return Err(invalid(format!(
                "stop {i}: lng {} is not a valid WGS84 longitude",
                s.lng
            )));
        }
        out.push(Location {
            address: s.address.clone(),
            lat: Some(s.lat),
            lng: Some(s.lng),
        });
    }
    Ok(out)
}

fn parse_backend(name: Option<&str>) -> Result<Backend, ErrorData> {
    match name {
        None => Ok(Backend::Haversine),
        Some(s) => Backend::parse(s).map_err(|e| invalid(e.to_string())),
    }
}

fn cost_unit(backend: Backend) -> &'static str {
    match backend {
        Backend::Haversine => "meters",
        Backend::Osrm | Backend::Google => "seconds",
    }
}

fn backend_name(backend: Backend) -> &'static str {
    match backend {
        Backend::Haversine => "haversine",
        Backend::Osrm => "osrm",
        Backend::Google => "google",
    }
}

// ---------------------------------------------------------------------------
// The server
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct OnTrackMcp {
    tool_router: ToolRouter<Self>,
    settings: Arc<Settings>,
}

impl OnTrackMcp {
    #[must_use]
    pub fn new() -> Self {
        Self::with_settings(Settings::from_env())
    }

    #[must_use]
    pub fn with_settings(settings: Settings) -> Self {
        Self {
            tool_router: Self::tool_router(),
            settings: Arc::new(settings),
        }
    }

    /// The `app_status` snapshot, shared by the tool and the MCP
    /// Apps status board ([`app`]) so the two surfaces can never
    /// drift: same settings read, same shape, same values.
    #[must_use]
    pub fn status_snapshot(&self) -> AppStatusResult {
        let s = &self.settings;
        AppStatusResult {
            app: "OnTrack".to_string(),
            server_name: "ontrack-mcp".to_string(),
            server_version: env!("CARGO_PKG_VERSION").to_string(),
            protocol_versions: vec![PROTOCOL_VERSION.as_str().to_string()],
            tools: TOOL_NAMES.iter().map(ToString::to_string).collect(),
            settings: SettingsSummary {
                osrm_base_url: s.osrm_base_url.clone(),
                google_maps_api_key_configured: !s.google_maps_api_key.is_empty(),
                arcgis_item_id_configured: !s.arcgis_item_id.is_empty(),
                whisper_model: s.whisper_model.clone(),
            },
        }
    }
}

impl Default for OnTrackMcp {
    fn default() -> Self {
        Self::new()
    }
}

#[tool_router]
impl OnTrackMcp {
    #[tool(
        description = "Report the OnTrack app/server state: versions, the protocol versions offered (2026-07-28 only), the tool inventory, and a non-secret settings summary.",
        meta = crate::app::tool_ui_meta(),
        annotations(
            title = "App status",
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn app_status(
        &self,
    ) -> Result<rmcp::handler::server::wrapper::Json<AppStatusResult>, ErrorData> {
        Ok(rmcp::handler::server::wrapper::Json(self.status_snapshot()))
    }

    #[tool(
        description = "Parse a stop-list file (CSV or spreadsheet) into an address list, using the app's own parser.",
        annotations(
            title = "Parse stop file",
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn parse_stop_file(
        &self,
        Parameters(req): Parameters<ParseStopFileRequest>,
    ) -> Result<rmcp::handler::server::wrapper::Json<ParseStopFileResult>, ErrorData> {
        let path = req.path.clone();
        let addresses =
            tokio::task::spawn_blocking(move || ontrack_core::parser::parse_addresses(&path))
                .await
                .map_err(|e| internal(format!("parser task failed: {e}")))?
                .map_err(|e| invalid(format!("could not parse stop file: {e}")))?;
        Ok(rmcp::handler::server::wrapper::Json(ParseStopFileResult {
            count: addresses.len(),
            addresses,
        }))
    }

    #[tool(
        description = "Geocode addresses to coordinates with the app's geocoders (Nominatim, or Google when requested and configured). Network-backed; unresolved addresses are reported, not dropped.",
        annotations(
            title = "Geocode stops",
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = true
        )
    )]
    async fn geocode_stops(
        &self,
        Parameters(req): Parameters<GeocodeStopsRequest>,
    ) -> Result<rmcp::handler::server::wrapper::Json<GeocodeStopsResult>, ErrorData> {
        if req.addresses.is_empty() {
            return Err(invalid("addresses must not be empty"));
        }
        if req.addresses.len() > MAX_STOPS {
            return Err(invalid(format!(
                "addresses exceeds the {MAX_STOPS}-stop bound (got {})",
                req.addresses.len()
            )));
        }
        if req.addresses.iter().any(|a| a.trim().is_empty()) {
            return Err(invalid("addresses must not contain empty entries"));
        }
        let key = if self.settings.google_maps_api_key.is_empty() {
            None
        } else {
            Some(self.settings.google_maps_api_key.clone())
        };
        let addresses = req.addresses.clone();
        let use_google = req.use_google;
        let locations = tokio::task::spawn_blocking(move || {
            ontrack_core::geocoder::geocode_addresses(&addresses, use_google, key.as_deref(), None)
        })
        .await
        .map_err(|e| internal(format!("geocoder task failed: {e}")))?;
        let resolved_count = locations.iter().filter(|l| l.is_resolved()).count();
        Ok(rmcp::handler::server::wrapper::Json(GeocodeStopsResult {
            resolved_count,
            stops: locations
                .iter()
                .map(|l| GeocodedStop {
                    address: l.address.clone(),
                    lat: l.lat,
                    lng: l.lng,
                    resolved: l.is_resolved(),
                })
                .collect(),
        }))
    }

    #[tool(
        description = "Build the pairwise distance matrix for resolved stops with the app's matrix backends. Haversine is offline and deterministic.",
        annotations(
            title = "Distance matrix",
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = true
        )
    )]
    async fn distance_matrix(
        &self,
        Parameters(req): Parameters<DistanceMatrixRequest>,
    ) -> Result<rmcp::handler::server::wrapper::Json<DistanceMatrixResult>, ErrorData> {
        let locations = validate_stops(&req.stops)?;
        let backend = parse_backend(req.backend.as_deref())?;
        let osrm_url = self.settings.osrm_base_url.clone();
        let google_key = self.settings.google_maps_api_key.clone();
        let matrix = tokio::task::spawn_blocking(move || {
            ontrack_core::matrix::build_distance_matrix(
                &locations,
                backend,
                Some(&osrm_url),
                Some(&google_key),
            )
        })
        .await
        .map_err(|e| internal(format!("matrix task failed: {e}")))?
        .map_err(|e| internal(format!("matrix build failed: {e}")))?;
        Ok(rmcp::handler::server::wrapper::Json(DistanceMatrixResult {
            backend: backend_name(backend).to_string(),
            unit: cost_unit(backend).to_string(),
            size: matrix.len(),
            matrix,
        }))
    }

    #[tool(
        description = "Optimize a route end-to-end — the app's controller pipeline: distance matrix, TSP solve (nearest-neighbor + 2-opt), and navigation links for the ordered stops. Deterministic under the haversine backend.",
        annotations(
            title = "Optimize route",
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = true
        )
    )]
    async fn optimize_route(
        &self,
        Parameters(req): Parameters<OptimizeRouteRequest>,
    ) -> Result<rmcp::handler::server::wrapper::Json<OptimizeRouteResult>, ErrorData> {
        let locations = validate_stops(&req.stops)?;
        let backend = parse_backend(req.backend.as_deref())?;
        let depot_index = req.depot_index.unwrap_or(0);
        if depot_index >= locations.len() {
            return Err(invalid(format!(
                "depot_index {depot_index} out of range for {} stops",
                locations.len()
            )));
        }
        let osrm_url = self.settings.osrm_base_url.clone();
        let google_key = self.settings.google_maps_api_key.clone();
        let open = req.open;
        let out = tokio::task::spawn_blocking(move || -> Result<_, String> {
            let matrix = ontrack_core::matrix::build_distance_matrix(
                &locations,
                backend,
                Some(&osrm_url),
                Some(&google_key),
            )
            .map_err(|e| format!("matrix build failed: {e}"))?;
            let config = SolverConfig {
                depot_index,
                ..SolverConfig::default()
            };
            let solved = if open {
                ontrack_core::solver::solve_open_tsp(&locations, &matrix, config)
            } else {
                ontrack_core::solver::solve_tsp(&locations, &matrix, config)
            }
            .map_err(|e| format!("solver failed: {e}"))?;
            let legs: Vec<RouteLeg> = solved
                .ordered_indices
                .windows(2)
                .map(|w| RouteLeg {
                    from_index: w[0],
                    to_index: w[1],
                    cost: matrix[w[0]][w[1]],
                })
                .collect();
            Ok(OptimizeRouteResult {
                maps_url: ontrack_core::exporter::build_maps_url(&solved.ordered_addresses),
                maps_urls_chunked: ontrack_core::exporter::build_maps_url_chunked(
                    &solved.ordered_addresses,
                ),
                ordered_addresses: solved.ordered_addresses.clone(),
                ordered_indices: solved.ordered_indices.clone(),
                total_cost: solved.total_duration_seconds,
                cost_unit: cost_unit(backend).to_string(),
                matrix_backend: backend_name(backend).to_string(),
                solver_backend: solved.backend_used.clone(),
                dropped_nodes: solved.dropped_nodes.clone(),
                legs,
            })
        })
        .await
        .map_err(|e| internal(format!("optimize task failed: {e}")))?
        .map_err(internal)?;
        Ok(rmcp::handler::server::wrapper::Json(out))
    }

    #[tool(
        description = "Export an ordered route to CSV using the app's exporter. Refuses to overwrite an existing file.",
        annotations(
            title = "Export route CSV",
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    async fn export_route_csv(
        &self,
        Parameters(req): Parameters<ExportRouteCsvRequest>,
    ) -> Result<rmcp::handler::server::wrapper::Json<ExportRouteCsvResult>, ErrorData> {
        if req.ordered_addresses.is_empty() {
            return Err(invalid("ordered_addresses must not be empty"));
        }
        if req.ordered_addresses.len() > MAX_STOPS {
            return Err(invalid(format!(
                "ordered_addresses exceeds the {MAX_STOPS}-stop bound (got {})",
                req.ordered_addresses.len()
            )));
        }
        let output_path = req.output_path.clone();
        if Path::new(&output_path).exists() {
            return Err(invalid(format!(
                "output file already exists, refusing to overwrite: {output_path}"
            )));
        }
        let addresses = req.ordered_addresses.clone();
        let rows = addresses.len();
        let path_for_write = output_path.clone();
        tokio::task::spawn_blocking(move || {
            ontrack_core::exporter::export_csv(&addresses, &path_for_write)
        })
        .await
        .map_err(|e| internal(format!("export task failed: {e}")))?
        .map_err(|e| internal(format!("export failed: {e}")))?;
        let bytes_written = std::fs::metadata(&output_path)
            .map(|m| m.len())
            .map_err(|e| internal(format!("export metadata failed: {e}")))?;
        Ok(rmcp::handler::server::wrapper::Json(ExportRouteCsvResult {
            output_path,
            bytes_written,
            rows,
        }))
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for OnTrackMcp {
    fn get_info(&self) -> ServerConfig {
        let mut capabilities = ServerCapabilities::builder()
            .enable_tools()
            .enable_resources()
            .build();
        capabilities.extensions = Some(crate::app::extension_capabilities());
        ServerConfig::new(capabilities)
            .with_server_info(rmcp::model::Implementation::new(
                "ontrack-mcp",
                env!("CARGO_PKG_VERSION"),
            ))
            .with_protocol_version(PROTOCOL_VERSION)
            .with_instructions(
                "OnTrack route optimization over ontrack-core: parse stop lists, \
                 geocode, build distance matrices, optimize routes, export CSV. \
                 Modern MCP era only (protocol 2026-07-28).",
            )
    }

    /// Modern-era only: this list is what `server/discover`
    /// advertises, what `initialize` negotiation may agree to, and
    /// what per-request protocol versions are validated against.
    /// Narrowing it to 2026-07-28 makes a legacy `initialize` fail
    /// with UNSUPPORTED_PROTOCOL_VERSION (-32022) by design.
    fn supported_protocol_versions(&self) -> Cow<'static, [ProtocolVersion]> {
        Cow::Borrowed(&[PROTOCOL_VERSION])
    }

    /// The one Apps surface: the status board. Served whether or
    /// not the client negotiated the extension (structural
    /// degradation — the page enhances the tool, never gates it).
    async fn list_resources(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListResourcesResult, ErrorData> {
        Ok(ListResourcesResult {
            resources: vec![crate::app::status_board_resource()],
            ..Default::default()
        })
    }

    /// Render the status board from a fresh `app_status` snapshot.
    /// The render touches only the in-memory settings snapshot: no
    /// network, no filesystem, no geocoder or solver calls.
    async fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<ReadResourceResponse, ErrorData> {
        if request.uri != crate::app::STATUS_BOARD_URI {
            return Err(invalid(format!("unknown resource: {}", request.uri)));
        }
        let snapshot = serde_json::to_value(self.status_snapshot())
            .map_err(|e| internal(format!("status snapshot failed to serialize: {e}")))?;
        let html = crate::app::render_status_board(&snapshot);
        Ok(rmcp::model::ReadResourceResult::new(vec![
            rmcp::model::ResourceContents::TextResourceContents {
                uri: crate::app::STATUS_BOARD_URI.to_string(),
                mime_type: Some(crate::app::APPS_MIME_TYPE.to_string()),
                text: html,
                meta: Some(crate::app::resource_meta()),
            },
        ])
        .into())
    }
}

/// Serve the MCP server over stdio (desktop agent harness / QA gate).
///
/// # Errors
/// Returns an error if the transport or the serving loop fails.
pub async fn serve_stdio() -> Result<()> {
    let service = OnTrackMcp::new().serve(rmcp::transport::stdio()).await?;
    service.waiting().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stop(address: &str, lat: f64, lng: f64) -> StopInput {
        StopInput {
            address: address.to_string(),
            lat,
            lng,
        }
    }

    #[test]
    fn validate_stops_accepts_resolved_stops() {
        let stops = vec![stop("a", 47.6, -122.3), stop("b", 47.7, -122.2)];
        let locs = validate_stops(&stops).expect("valid stops");
        assert_eq!(locs.len(), 2);
        assert!(locs.iter().all(Location::is_resolved));
    }

    #[test]
    fn validate_stops_refuses_empty_and_oversized() {
        assert!(validate_stops(&[]).is_err());
        let many: Vec<_> = (0..=MAX_STOPS).map(|i| stop("x", 0.0, i as f64)).collect();
        assert!(validate_stops(&many).is_err());
    }

    #[test]
    fn validate_stops_refuses_bad_coordinates() {
        assert!(validate_stops(&[stop("a", 91.0, 0.0)]).is_err());
        assert!(validate_stops(&[stop("a", 0.0, -181.0)]).is_err());
        assert!(validate_stops(&[stop("a", f64::NAN, 0.0)]).is_err());
        assert!(validate_stops(&[stop("a", 0.0, f64::INFINITY)]).is_err());
        assert!(validate_stops(&[stop("  ", 0.0, 0.0)]).is_err());
    }

    #[test]
    fn backend_parsing_is_strict() {
        assert_eq!(parse_backend(None).ok(), Some(Backend::Haversine));
        assert_eq!(parse_backend(Some("osrm")).ok(), Some(Backend::Osrm));
        assert!(parse_backend(Some("carrier-pigeon")).is_err());
    }
}
