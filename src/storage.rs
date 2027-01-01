use anyhow::Result;
use std::fs;
use std::path::{Path, PathBuf};

use crate::models::{CachedCatalog, Endpoint, StoredSessions, UserPreferencesCache};

/// Resolves the per-OS persistent plugin data directory path without creating it on disk
/// (`%APPDATA%\winc-leetcode` on Windows, `~/Library/Application Support/winc-leetcode` on macOS,
/// `~/.config/winc-leetcode` on Linux).
pub fn app_data_dir_path() -> PathBuf {
    let base = dirs::config_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("winc-leetcode")
}

/// Ensures the plugin data directory exists with user-only (`0700`) permissions on Unix.
pub fn ensure_app_data_dir() -> Result<PathBuf> {
    let dir = app_data_dir_path();
    ensure_private_dir(&dir)?;
    Ok(dir)
}

pub fn ensure_private_dir(dir: &Path) -> Result<()> {
    fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

/// Writes sensitive data atomically with `0600` permissions from creation on Unix so other
/// local users cannot read stored cookies.
fn write_private_file(path: &Path, bytes: &[u8]) -> Result<()> {
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

        let parent = path.parent().unwrap_or_else(|| Path::new("."));
        ensure_private_dir(parent)?;
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("sessions.json");
        let tmp_path = parent.join(format!(".{file_name}.tmp.{}", std::process::id()));
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp_path)?;
        f.set_permissions(fs::Permissions::from_mode(0o600))?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp_path, path)?;
        Ok(())
    }
    #[cfg(not(unix))]
    {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(path, bytes)?;
        Ok(())
    }
}

/// Returns true if `ws_path` is explicitly recognized as a dedicated LeetCode workspace:
/// named `.winc-leetcode`/`winc-leetcode`/`.leetcode`/`leetcode`, or marked with `.winc-lc/`.
///
/// Folders recognized only by a stray `@lc app=` file in the root are NOT auto-recognized
/// so opening or working in ordinary projects never writes `.winc-lc` or LSP config files
/// without explicit user confirmation.
pub fn is_recognized_leetcode_workspace(ws_path: &Path) -> bool {
    if !ws_path.is_dir() {
        return false;
    }
    let named_lc = ws_path
        .file_name()
        .and_then(|n| n.to_str())
        .map(|n| {
            n.eq_ignore_ascii_case(".winc-leetcode")
                || n.eq_ignore_ascii_case("winc-leetcode")
                || n.eq_ignore_ascii_case(".leetcode")
                || n.eq_ignore_ascii_case("leetcode")
        })
        .unwrap_or(false);
    named_lc || ws_path.join(".winc-lc").is_dir()
}

/// Returns true if `ws_path` directly contains a file with an `@lc app=` header in its root.
/// Used only to clarify the confirmation picker prompt (never for silent file writes).
pub fn workspace_has_root_lc_file(ws_path: &Path) -> bool {
    if !ws_path.is_dir() {
        return false;
    }
    let Ok(entries) = fs::read_dir(ws_path) else {
        return false;
    };
    let mut checked = 0usize;
    for entry in entries.flatten() {
        if checked >= 64 {
            break;
        }
        let p = entry.path();
        if !p.is_file() {
            continue;
        }
        checked += 1;
        if has_lc_header_prefix(&p) {
            return true;
        }
    }
    false
}

fn has_lc_header_prefix(path: &Path) -> bool {
    use std::io::Read;
    let Ok(mut f) = fs::File::open(path) else {
        return false;
    };
    let mut buf = [0u8; 512];
    let Ok(n) = f.read(&mut buf) else {
        return false;
    };
    let head = String::from_utf8_lossy(&buf[..n]);
    head.contains("@lc app=")
}

/// Marks a user-chosen workspace directory with `.winc-lc/` so it is automatically recognized
/// as an independent LeetCode solutions folder without locking the global `workspaceFolder`.
pub fn mark_workspace_as_leetcode_dir(ws_path: &Path) -> Result<()> {
    fs::create_dir_all(ws_path.join(".winc-lc"))?;
    Ok(())
}

/// Resolves the solutions directory path without creating it on disk.
///
/// Priority:
/// 1. Explicit `workspaceFolder` setting (`configured`) when non-empty.
/// 2. Current workspace root when recognized as a dedicated LeetCode workspace.
/// 3. `~/.winc-leetcode` by default so ordinary project workspaces are never polluted.
pub fn resolve_solutions_dir_path(workspace_path: Option<&str>, configured: &str) -> PathBuf {
    if !configured.trim().is_empty() {
        return expand_tilde(configured.trim());
    }
    if let Some(ws) = workspace_path {
        if !ws.trim().is_empty() {
            let ws_path = PathBuf::from(ws);
            if is_recognized_leetcode_workspace(&ws_path) {
                return ws_path;
            }
        }
    }
    let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
    home.join(".winc-leetcode")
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
    app_data_dir_path().join("sessions.json")
}

fn prefs_path() -> PathBuf {
    app_data_dir_path().join("preferences.json")
}

fn catalog_path(endpoint: Endpoint) -> PathBuf {
    let name = match endpoint {
        Endpoint::Cn => "catalog-cn.json",
        Endpoint::Com => "catalog-com.json",
    };
    app_data_dir_path().join(name)
}

pub fn load_sessions() -> StoredSessions {
    let path = sessions_path();
    #[cfg(unix)]
    if path.exists() {
        use std::os::unix::fs::PermissionsExt;
        if let Some(parent) = path.parent() {
            let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
        }
        let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
    }
    fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_sessions_in_dir(dir: &Path, sessions: &StoredSessions) -> Result<()> {
    ensure_private_dir(dir)?;
    let path = dir.join("sessions.json");
    let json = serde_json::to_string_pretty(sessions)?;
    write_private_file(&path, json.as_bytes())
}

pub fn save_sessions(sessions: &StoredSessions) -> Result<()> {
    let dir = ensure_app_data_dir()?;
    save_sessions_in_dir(&dir, sessions)
}

pub fn load_preferences() -> UserPreferencesCache {
    let path = prefs_path();
    fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save_preferences(prefs: &UserPreferencesCache) -> Result<()> {
    let dir = ensure_app_data_dir()?;
    let json = serde_json::to_string_pretty(prefs)?;
    fs::write(dir.join("preferences.json"), json)?;
    Ok(())
}

pub fn load_catalog(endpoint: Endpoint) -> Option<CachedCatalog> {
    let path = catalog_path(endpoint);
    fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
}

pub fn save_catalog(catalog: &CachedCatalog) -> Result<()> {
    let dir = ensure_app_data_dir()?;
    let name = match catalog.endpoint {
        Endpoint::Cn => "catalog-cn.json",
        Endpoint::Com => "catalog-com.json",
    };
    let json = serde_json::to_string(catalog)?;
    fs::write(dir.join(name), json)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::UserSession;

    #[test]
    fn saves_and_restricts_sessions_file() {
        let dir = std::env::temp_dir().join(format!("winc_lc_storage_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);

        let mut sessions = StoredSessions::default();
        sessions.set(UserSession {
            endpoint: Endpoint::Cn,
            username: "tester".to_string(),
            is_premium: false,
            cookie_header: "LEETCODE_SESSION=secret; csrftoken=tok".to_string(),
            csrf_token: "tok".to_string(),
        });
        save_sessions_in_dir(&dir, &sessions).unwrap();

        let file_path = dir.join("sessions.json");
        assert!(file_path.exists());
        let loaded: StoredSessions =
            serde_json::from_str(&fs::read_to_string(&file_path).unwrap()).unwrap();
        assert_eq!(
            loaded.get(Endpoint::Cn).map(|s| s.username.as_str()),
            Some("tester")
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let dir_mode = fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
            let file_mode = fs::metadata(&file_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(dir_mode, 0o700);
            assert_eq!(file_mode, 0o600);
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolves_default_solutions_dir_without_polluting_normal_projects() {
        let dir = std::env::temp_dir().join(format!("winc_lc_ws_resolve_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let normal_proj = dir.join("console");
        let dedicated_lc = dir.join("my_algo_repo");
        fs::create_dir_all(&normal_proj).unwrap();
        fs::create_dir_all(dedicated_lc.join(".winc-lc")).unwrap();

        // Explicit setting wins verbatim (no nested `leetcode/` subfolder)
        let custom = dir.join("custom_solutions");
        assert_eq!(
            resolve_solutions_dir_path(
                Some(normal_proj.to_str().unwrap()),
                custom.to_str().unwrap()
            ),
            custom
        );

        // Normal project workspace falls back to ~/.winc-leetcode
        let home_default = dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(".winc-leetcode");
        assert_eq!(
            resolve_solutions_dir_path(Some(normal_proj.to_str().unwrap()), ""),
            home_default
        );

        // Dedicated solutions workspace marked with .winc-lc/ uses itself directly
        assert_eq!(
            resolve_solutions_dir_path(Some(dedicated_lc.to_str().unwrap()), ""),
            dedicated_lc
        );

        // Workspace already named .winc-leetcode or .leetcode uses itself directly
        let named = dir.join(".winc-leetcode");
        fs::create_dir_all(&named).unwrap();
        assert_eq!(
            resolve_solutions_dir_path(Some(named.to_str().unwrap()), ""),
            named
        );

        // Workspace with only a stray `@lc app=` file in root is NOT auto-recognized without confirmation
        let with_lc_file = dir.join("my_custom_algo");
        fs::create_dir_all(&with_lc_file).unwrap();
        fs::write(
            with_lc_file.join("1.two-sum.cpp"),
            "/* @lc app=leetcode.cn id=1 lang=cpp */\n",
        )
        .unwrap();
        assert!(workspace_has_root_lc_file(&with_lc_file));
        assert!(!is_recognized_leetcode_workspace(&with_lc_file));
        assert_eq!(
            resolve_solutions_dir_path(Some(with_lc_file.to_str().unwrap()), ""),
            home_default
        );

        let _ = fs::remove_dir_all(&dir);
    }
}
