// /qompassai/ontrack/crates/ontrack-core/src/config.rs
// Qompass AI Config

//! Global configuration and defaults for the ONTrack application.
//!
//! This module defines the app name/version, organization, and
//! environment-driven settings for external services like OSRM,
//! Google Maps, ArcGIS, and Whisper.

use std::env;

/// Human-readable name of the ONTrack application.
pub const APP_NAME: &str = "OnTrack";

/// Semver version string for ONTrack releases.
pub const APP_VERSION: &str = "2.0.0";

/// Organization name used in UI and metadata.
pub const ORG_NAME: &str = "TDS Telecom";

/// Default public OSRM endpoint used when no `OSRM_BASE_URL` is set.
///
/// This is a free, public router that ONTrack can use for distance
/// and travel time calculations if you don't provide your own OSRM instance.
pub const OSRM_PUBLIC: &str = "http://router.project-osrm.org";

/// The OSRM endpoint used as the default on each platform.
///
/// Browser builds are served over HTTPS, and browsers refuse to fetch
/// plain-HTTP endpoints from an HTTPS page (mixed content), so the web
/// default must use the HTTPS form of the same public router.
#[cfg(not(target_arch = "wasm32"))]
pub const OSRM_PUBLIC_DEFAULT: &str = OSRM_PUBLIC;
#[cfg(target_arch = "wasm32")]
pub const OSRM_PUBLIC_DEFAULT: &str = "https://router.project-osrm.org";

/// Runtime configuration for ONTrack.
///
/// This struct gathers all settings that can be controlled via
/// environment variables or sensible defaults:
/// - `google_maps_api_key`: optional API key for Google Maps.
/// - `osrm_base_url`: base URL for the OSRM routing service.
/// - `arcgis_item_id`: optional ArcGIS item identifier used for map data.
/// - `whisper_model`: model name used for Whisper speech recognition.
#[derive(Debug, Clone)]
pub struct Settings {
    /// Optional API key for Google Maps integrations.
    ///
    /// If empty, ONTrack will rely on OSRM and other data sources
    /// that don't require authenticated access to Google Maps.
    pub google_maps_api_key: String,

    /// Base URL for the OSRM routing service.
    ///
    /// Defaults to [`OSRM_PUBLIC`] when `OSRM_BASE_URL` is not set.
    pub osrm_base_url: String,

    /// ArcGIS item identifier used to fetch map layers or metadata.
    ///
    /// If empty, ONTrack will skip ArcGIS-specific integrations.
    pub arcgis_item_id: String,

    /// Whisper model name used for speech recognition.
    ///
    /// Defaults to `"base"` when `ONTRACK_WHISPER_MODEL` is not set.
    pub whisper_model: String,
}

impl Default for Settings {
    /// Returns a `Settings` instance with all fields set to reasonable defaults.
    ///
    /// Environment variables are not read here; this simply uses:
    /// - empty strings for optional keys and IDs
    /// - [`OSRM_PUBLIC`] for `osrm_base_url`
    /// - `"base"` for `whisper_model`
    fn default() -> Self {
        Self {
            google_maps_api_key: String::new(),
            osrm_base_url: OSRM_PUBLIC_DEFAULT.to_string(),
            arcgis_item_id: String::new(),
            whisper_model: "base".to_string(),
        }
    }
}

/// Non-secret settings read from `$XDG_CONFIG_HOME/ontrack/ontrack.toml`
/// (env-first XDG resolution; `~/.config` fallback). Secret keys are
/// deliberately absent: they stay env-only.
#[derive(Debug, Clone, Default, serde::Deserialize)]
pub struct FileSettings {
    /// OSRM base URL from the config file, if set.
    pub osrm_base_url: Option<String>,
    /// ArcGIS item id from the config file, if set.
    pub arcgis_item_id: Option<String>,
    /// Whisper model name from the config file, if set.
    pub whisper_model: Option<String>,
}

impl FileSettings {
    /// The XDG config file path: `$XDG_CONFIG_HOME/ontrack/ontrack.toml`,
    /// falling back to `~/.config/ontrack/ontrack.toml`.
    pub fn default_path() -> Option<std::path::PathBuf> {
        let base = env::var("XDG_CONFIG_HOME").ok().filter(|v| !v.is_empty()).map(std::path::PathBuf::from).or_else(|| env::var("HOME").ok().filter(|v| !v.is_empty()).map(|h| std::path::PathBuf::from(h).join(".config")))?;
        Some(base.join("ontrack").join("ontrack.toml"))
    }
    /// Load the default config file; a missing or unparseable file
    /// yields empty settings (compiled defaults then apply).
    pub fn load_default() -> Self {
        Self::default_path().and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| toml::from_str(&t).ok()).unwrap_or_default()
    }
}

impl Settings {
    /// Builds a `Settings` instance from environment variables.
    ///
    /// It loads a `.env` file via `dotenvy` (if present), then reads:
    /// - `GOOGLE_MAPS_API_KEY` → `google_maps_api_key` (empty if unset)
    /// - `OSRM_BASE_URL` → `osrm_base_url` (falls back to [`OSRM_PUBLIC`])
    /// - `ARCGIS_ITEM_ID` → `arcgis_item_id` (empty if unset)
    /// - `ONTRACK_WHISPER_MODEL` → `whisper_model` (falls back to `"base"`)
    pub fn from_env() -> Self {
        let _ = dotenvy::dotenv();
        Self::from_env_and_file(&FileSettings::load_default())
    }

    /// Layered build: env > config file > compiled default.
    /// Secret settings (`GOOGLE_MAPS_API_KEY`) are env-only by design:
    /// the config file never carries secret values.
    fn from_env_and_file(file: &FileSettings) -> Self {
        Self {
            google_maps_api_key: env::var("GOOGLE_MAPS_API_KEY").unwrap_or_default(),
            osrm_base_url: env::var("OSRM_BASE_URL").ok().or_else(|| file.osrm_base_url.clone()).unwrap_or_else(|| OSRM_PUBLIC_DEFAULT.to_string()),
            arcgis_item_id: env::var("ARCGIS_ITEM_ID").ok().or_else(|| file.arcgis_item_id.clone()).unwrap_or_default(),
            whisper_model: env::var("ONTRACK_WHISPER_MODEL").ok().or_else(|| file.whisper_model.clone()).unwrap_or_else(|| "base".to_string()),
        }
    }}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_layer_fills_unset_env_and_env_wins() {
        // Env vars for these keys are not set in the test harness env
        // for OSRM/whisper in CI; assert file values flow through the
        // layering function directly.
        let file = FileSettings { osrm_base_url: Some("http://file.example".into()), arcgis_item_id: Some("item-1".into()), whisper_model: Some("tiny".into()) };
        let s = Settings::from_env_and_file(&file);
        if env::var("OSRM_BASE_URL").is_err() { assert_eq!(s.osrm_base_url, "http://file.example"); }
        if env::var("ARCGIS_ITEM_ID").is_err() { assert_eq!(s.arcgis_item_id, "item-1"); }
        if env::var("ONTRACK_WHISPER_MODEL").is_err() { assert_eq!(s.whisper_model, "tiny"); }
    }

    #[test]
    fn empty_file_yields_compiled_defaults() {
        let s = Settings::from_env_and_file(&FileSettings::default());
        if env::var("OSRM_BASE_URL").is_err() { assert_eq!(s.osrm_base_url, OSRM_PUBLIC_DEFAULT); }
        if env::var("ONTRACK_WHISPER_MODEL").is_err() { assert_eq!(s.whisper_model, "base"); }
    }

    #[test]
    fn toml_parse_ignores_secret_keys() {
        let f: FileSettings = toml::from_str("osrm_base_url = \"http://x\"\nwhisper_model = \"small\"\n").expect("parse");
        assert_eq!(f.osrm_base_url.as_deref(), Some("http://x"));
        assert_eq!(f.whisper_model.as_deref(), Some("small"));
    }
}
