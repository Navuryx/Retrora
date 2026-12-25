use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

pub const DEFAULT_API_BASE: &str = "https://api.retrora.org";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct AdminConfig {
    pub api_base: String,
    pub username: String,
    pub access_token: String,
    pub refresh_token: String,
    #[serde(default)]
    pub use_24h_time: bool,
}

impl Default for AdminConfig {
    fn default() -> Self {
        Self {
            api_base: DEFAULT_API_BASE.to_string(),
            username: String::new(),
            access_token: String::new(),
            refresh_token: String::new(),
            use_24h_time: false,
        }
    }
}

pub fn normalize_base_url(input: &str) -> String {
    let trimmed = input.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        DEFAULT_API_BASE.to_string()
    } else {
        trimmed.to_string()
    }
}

pub fn config_path() -> Option<PathBuf> {
    dirs::config_dir().map(|dir| dir.join("retrora-admin").join("config.json"))
}

pub fn load_config() -> AdminConfig {
    let Some(path) = config_path() else {
        return AdminConfig::default();
    };
    let Ok(bytes) = fs::read(path) else {
        return AdminConfig::default();
    };
    let mut cfg = serde_json::from_slice::<AdminConfig>(&bytes).unwrap_or_default();
    cfg.api_base = normalize_base_url(&cfg.api_base);
    cfg
}

pub fn save_config(cfg: &AdminConfig) -> Result<(), String> {
    let path = config_path().ok_or_else(|| "Could not locate config directory.".to_string())?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Could not create config directory: {e}"))?;
    }
    let payload = serde_json::to_vec_pretty(cfg)
        .map_err(|e| format!("Could not serialize config: {e}"))?;
    fs::write(path, payload).map_err(|e| format!("Could not write config: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_trailing_slashes_and_empty_input() {
        assert_eq!(normalize_base_url("https://api.retrora.org///"), "https://api.retrora.org");
        assert_eq!(normalize_base_url("   "), DEFAULT_API_BASE);
        assert_eq!(normalize_base_url(" http://127.0.0.1:8080/ "), "http://127.0.0.1:8080");
    }

    #[test]
    fn config_round_trips_as_json() {
        let cfg = AdminConfig {
            api_base: "https://api.retrora.org".to_string(),
            username: "Owner".to_string(),
            access_token: "tok-123".to_string(),
            refresh_token: "ref-456".to_string(),
            use_24h_time: false,
        };
        let json = serde_json::to_string(&cfg).unwrap();
        let parsed: AdminConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(cfg, parsed);
    }
}
