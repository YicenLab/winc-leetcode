use anyhow::Result;
use std::fs;
use std::path::PathBuf;

use crate::models::{CachedCatalog, Endpoint, StoredSessions, UserPreferencesCache};

/// Returns the per-OS persistent plugin data directory (`%APPDATA%\winc-leetcode` on Windows,
/// `~/Library/Application Support/winc-leetcode` on macOS, `~/.config/winc-leetcode` on Linux).
pub fn app_data_dir() -> PathBuf {
    let base = dirs::config_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("."));
    let dir = base.join("winc-leetcode");
    let _ = fs::create_dir_all(&dir);
    dir
}

/// Resolves the solutions directory path without creating it on disk.
pub fn resolve_solutions_dir_path(workspace_path: Option<&str>, configured: &str) -> PathBuf {
    if !configured.trim().is_empty() {
        return expand_tilde(configured.trim());
    }
    if let Some(ws) = workspace_path {
        if !ws.trim().is_empty() {
            let ws_path = PathBuf::from(ws);
            let already_lc_dir = ws_path
                .file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.eq_ignore_ascii_case(".leetcode") || n.eq_ignore_ascii_case("leetcode"))
                .unwrap_or(false);
            return if already_lc_dir {
                ws_path
            } else {
                ws_path.join("leetcode")
            };
        }
    }
    let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
    home.join(".leetcode")
}

pub fn default_solutions_dir(workspace_path: Option<&str>, configured: &str) -> PathBuf {
    let p = resolve_solutions_dir_path(workspace_path, configured);
    let _ = fs::create_dir_all(&p);
    p
}

fn expand_tilde(path: &str) -> PathBuf {
    if let Some(rest) = path.strip_prefix("~/").or_else(|| path.strip_prefix("~\\")) {
        if let Some(home) = dirs::home_dir() {
            return home.join(rest);
        }
    }
    PathBuf::from(path)
}

fn sessions_path() -> PathBuf {
    app_data_dir().join("sessions.json")
}

fn prefs_path() -> PathBuf {
    app_data_dir().join("preferences.json")
}

fn catalog_path(endpoint: Endpoint) -> PathBuf {
    let name = match endpoint {
        Endpoint::Cn => "catalog-cn.json",
        Endpoint::Com => "catalog-com.json",
    };
    app_data_dir().join(name)
}

pub fn load_sessions() -> StoredSessions {
    let path = sessions_path();
    fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save_sessions(sessions: &StoredSessions) -> Result<()> {
    let path = sessions_path();
    let json = serde_json::to_string_pretty(sessions)?;
    fs::write(path, json)?;
    Ok(())
}

pub fn load_preferences() -> UserPreferencesCache {
    let path = prefs_path();
    fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save_preferences(prefs: &UserPreferencesCache) -> Result<()> {
    let path = prefs_path();
    let json = serde_json::to_string_pretty(prefs)?;
    fs::write(path, json)?;
    Ok(())
}

pub fn load_catalog(endpoint: Endpoint) -> Option<CachedCatalog> {
    let path = catalog_path(endpoint);
    fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
}

pub fn save_catalog(catalog: &CachedCatalog) -> Result<()> {
    let path = catalog_path(catalog.endpoint);
    let json = serde_json::to_string(catalog)?;
    fs::write(path, json)?;
    Ok(())
}
