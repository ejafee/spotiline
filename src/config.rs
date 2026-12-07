use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const DEFAULT_PORT: u16 = 47836;

/// Environment variable that explicitly opts into restricted plaintext file storage
/// when no OS keychain is available (e.g., headless Linux / SSH sessions).
pub const ALLOW_PLAINTEXT_STORAGE_ENV: &str = "SPOTILINE_ALLOW_PLAINTEXT_STORAGE";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    #[serde(default = "default_port")]
    pub port: u16,
    #[serde(default = "default_audio_backend")]
    pub audio_backend: String,
    #[serde(default)]
    pub ui: UiConfig,
    #[serde(default)]
    pub credentials: CredentialsConfig,
    #[serde(default)]
    pub token: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CredentialsConfig {
    pub client_id: Option<String>,
    pub client_secret: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UiConfig {
    #[serde(default = "default_bg")]
    pub color_bg: String,
    #[serde(default = "default_highlight")]
    pub color_highlight: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            port: DEFAULT_PORT,
            audio_backend: "auto".to_string(),
            ui: UiConfig::default(),
            credentials: CredentialsConfig::default(),
            token: None,
        }
    }
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            color_bg: "#121212".to_string(),
            color_highlight: "#1DB954".to_string(),
        }
    }
}

fn default_port() -> u16 {
    DEFAULT_PORT
}

fn default_audio_backend() -> String {
    "auto".to_string()
}

fn default_bg() -> String {
    "#121212".to_string()
}

fn default_highlight() -> String {
    "#1DB954".to_string()
}

pub fn parse_env_bool(val: Option<&str>) -> bool {
    matches!(
        val.map(|v| v.trim().to_ascii_lowercase()).as_deref(),
        Some("1" | "true" | "yes")
    )
}

pub fn allow_plaintext_storage() -> bool {
    parse_env_bool(std::env::var(ALLOW_PLAINTEXT_STORAGE_ENV).ok().as_deref())
}

fn get_config_dir() -> PathBuf {
    dirs::config_dir()
        .or_else(|| dirs::home_dir().map(|h| h.join(".config")))
        .map(|p| p.join("spotiline"))
        .unwrap_or_else(|| PathBuf::from(".spotiline"))
}

pub fn get_config_path() -> PathBuf {
    get_config_dir().join("config.toml")
}

pub fn get_credentials_path() -> PathBuf {
    get_config_dir().join("credentials.toml")
}

pub fn get_token_path() -> PathBuf {
    get_config_dir().join("token.json")
}

pub fn load_config() -> Config {
    let path = get_config_path();

    if !path.exists() {
        return Config::default();
    }

    match std::fs::read_to_string(&path) {
        Ok(content) => toml::from_str(&content).unwrap_or_default(),
        Err(_) => Config::default(),
    }
}

fn write_secret_file(path: &Path, content: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            if !parent.exists() {
                std::fs::DirBuilder::new()
                    .recursive(true)
                    .mode(0o700)
                    .create(parent)?;
            }
        }
        #[cfg(not(unix))]
        {
            std::fs::create_dir_all(parent)?;
        }
    }

    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)?;
        file.write_all(content.as_bytes())?;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    }

    #[cfg(not(unix))]
    {
        std::fs::write(path, content)?;
    }

    Ok(())
}

pub fn load_credentials() -> CredentialsConfig {
    let path = get_credentials_path();
    if !path.exists() {
        return CredentialsConfig::default();
    }
    match std::fs::read_to_string(&path) {
        Ok(content) => toml::from_str(&content).unwrap_or_default(),
        Err(_) => CredentialsConfig::default(),
    }
}

pub fn save_credentials(creds: &CredentialsConfig) -> Result<()> {
    let path = get_credentials_path();
    let content = toml::to_string_pretty(creds)?;
    write_secret_file(&path, &content)
}

pub fn remove_credentials_file() -> Result<()> {
    let path = get_credentials_path();
    if path.exists() {
        std::fs::remove_file(&path)?;
    }
    Ok(())
}

/// Loads token from the dedicated fallback `token.json` file (if present).
pub fn load_token_from_file() -> Option<String> {
    let path = get_token_path();
    if !path.exists() {
        return None;
    }
    std::fs::read_to_string(path)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Saves token to the dedicated restricted `token.json` file (never touches `config.toml`).
pub fn save_token_to_file(token: &str) -> Result<()> {
    let path = get_token_path();
    write_secret_file(&path, token)
}

pub fn remove_token_file() -> Result<()> {
    let path = get_token_path();
    if path.exists() {
        std::fs::remove_file(&path)?;
    }
    Ok(())
}

/// Reads a legacy plaintext `token` stored inside `config.toml` (written by v1.1.4–v1.2.2).
pub fn load_legacy_token_from_config() -> Option<String> {
    load_config()
        .token
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Loads token from either `token.json` or the legacy `config.toml` field.
pub fn load_any_file_token() -> Option<String> {
    load_token_from_file().or_else(load_legacy_token_from_config)
}

/// Removes only the legacy `token` key from `config.toml` while preserving all other keys.
pub fn clear_legacy_token_from_config() -> Result<bool> {
    let path = get_config_path();
    clear_legacy_token_at_path(&path)
}

fn clear_legacy_token_at_path(path: &Path) -> Result<bool> {
    if !path.exists() {
        return Ok(false);
    }
    let content = std::fs::read_to_string(path)?;
    let mut table: toml::Table = toml::from_str(&content)?;
    if table.remove("token").is_some() {
        let updated = toml::to_string_pretty(&table)?;
        std::fs::write(path, updated)?;
        return Ok(true);
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_env_bool() {
        assert!(parse_env_bool(Some("1")));
        assert!(parse_env_bool(Some("true")));
        assert!(parse_env_bool(Some("TRUE")));
        assert!(parse_env_bool(Some(" yes ")));
        assert!(!parse_env_bool(Some("0")));
        assert!(!parse_env_bool(Some("false")));
        assert!(!parse_env_bool(Some("")));
        assert!(!parse_env_bool(None));
    }

    #[test]
    fn test_clear_legacy_token_preserves_other_keys() {
        let dir = std::env::temp_dir().join(format!("spotiline_cfg_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let cfg_path = dir.join("config.toml");

        let raw = r##"
port = 49999
token = "secret-token-json"

[ui]
color_bg = "#000000"
color_highlight = "#1DB954"

[daemon]
custom_key = "keep-me"
"##;
        std::fs::write(&cfg_path, raw).unwrap();

        assert!(clear_legacy_token_at_path(&cfg_path).unwrap());
        let after = std::fs::read_to_string(&cfg_path).unwrap();
        assert!(!after.contains("secret-token-json"));
        assert!(after.contains("port = 49999"));
        assert!(after.contains("custom_key = \"keep-me\""));

        // Second call is a no-op
        assert!(!clear_legacy_token_at_path(&cfg_path).unwrap());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_config_dir_never_starts_with_literal_tilde() {
        let path = get_config_path();
        assert!(!path.to_string_lossy().starts_with('~'));
    }
}
