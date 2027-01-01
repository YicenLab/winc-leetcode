use anyhow::{anyhow, Context, Result};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::process::Command;
use tokio_tungstenite::tungstenite::Message;

use crate::leetcode::LeetCodeApi;
use crate::models::{Endpoint, UserSession};
use crate::storage::{app_data_dir_path, ensure_app_data_dir, ensure_private_dir};

/// Detects the user's OS default HTTPS browser executable across Windows, macOS, and Linux.
///
/// - **Windows**: Registry `UserChoiceLatest\ProgId` (Windows 11 24H2+) -> legacy `UserChoice` -> `shell\open\command`
/// - **macOS**: LaunchServices `LSHandlers` (`https`) via `plutil` -> `mdfind` bundle lookup -> `CFBundleExecutable`
/// - **Linux**: `xdg-settings get default-web-browser` / `xdg-mime query default x-scheme-handler/https` -> `.desktop` `Exec=`
#[cfg(target_os = "windows")]
pub fn detect_default_browser() -> Option<PathBuf> {
    use std::process::Command as StdCommand;

    // Windows 11 (24H2+) stores the active association under `UserChoiceLatest\ProgId`,
    // while leaving the legacy `UserChoice` key stale (often MSEdgeHTM).
    let prog_id_keys = [
        r"HKCU\Software\Microsoft\Windows\Shell\Associations\UrlAssociations\https\UserChoiceLatest\ProgId",
        r"HKCU\Software\Microsoft\Windows\Shell\Associations\UrlAssociations\https\UserChoice",
        r"HKCU\Software\Microsoft\Windows\Shell\Associations\UrlAssociations\http\UserChoiceLatest\ProgId",
        r"HKCU\Software\Microsoft\Windows\Shell\Associations\UrlAssociations\http\UserChoice",
    ];

    let mut prog_id = None;
    for key in prog_id_keys {
        if let Ok(out) = StdCommand::new("reg")
            .args(["query", key, "/v", "ProgId"])
            .output()
        {
            if out.status.success() {
                let stdout = String::from_utf8_lossy(&out.stdout);
                if let Some(id) = parse_reg_sz_value(&stdout, "ProgId") {
                    prog_id = Some(id);
                    break;
                }
            }
        }
    }
    let prog_id = prog_id?;

    for cmd_key in [
        format!(r"HKCU\Software\Classes\{prog_id}\shell\open\command"),
        format!(r"HKCR\{prog_id}\shell\open\command"),
    ] {
        if let Ok(out2) = StdCommand::new("reg")
            .args(["query", &cmd_key, "/ve"])
            .output()
        {
            if out2.status.success() {
                let stdout2 = String::from_utf8_lossy(&out2.stdout);
                if let Some(raw_cmd) = parse_reg_default_value(&stdout2) {
                    if let Some(exe) = parse_command_exe(&raw_cmd) {
                        let pb = PathBuf::from(exe);
                        if pb.is_file() {
                            return Some(pb);
                        }
                    }
                }
            }
        }
    }
    None
}

#[cfg(target_os = "macos")]
pub fn detect_default_browser() -> Option<PathBuf> {
    use std::process::Command as StdCommand;

    let home = dirs::home_dir()?;
    let plist_path = home.join(
        "Library/Preferences/com.apple.LaunchServices/com.apple.launchservices.secure.plist",
    );
    let out = StdCommand::new("plutil")
        .args(["-convert", "json", "-o", "-"])
        .arg(&plist_path)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let bundle_id = parse_macos_https_bundle_id(&String::from_utf8_lossy(&out.stdout))?;

    // Locate .app bundle via Spotlight (mdfind), with well-known /Applications fallback
    let app_bundle = find_macos_app_bundle(&bundle_id)?;
    let info_plist = app_bundle.join("Contents/Info.plist");
    let exec_out = StdCommand::new("plutil")
        .args(["-extract", "CFBundleExecutable", "raw", "-o", "-"])
        .arg(&info_plist)
        .output()
        .ok()?;
    if !exec_out.status.success() {
        return None;
    }
    let exec_name = String::from_utf8_lossy(&exec_out.stdout).trim().to_string();
    if exec_name.is_empty() {
        return None;
    }
    let bin = app_bundle.join("Contents/MacOS").join(exec_name);
    bin.is_file().then_some(bin)
}

#[cfg(target_os = "macos")]
fn find_macos_app_bundle(bundle_id: &str) -> Option<PathBuf> {
    use std::process::Command as StdCommand;

    let query = format!("kMDItemCFBundleIdentifier == '{bundle_id}'");
    if let Ok(out) = StdCommand::new("mdfind").arg(&query).output() {
        if out.status.success() {
            for line in String::from_utf8_lossy(&out.stdout).lines() {
                let p = PathBuf::from(line.trim());
                if p.extension().and_then(|e| e.to_str()) == Some("app") && p.is_dir() {
                    return Some(p);
                }
            }
        }
    }

    let known = match bundle_id.to_ascii_lowercase().as_str() {
        "com.google.chrome" => Some("/Applications/Google Chrome.app"),
        "com.microsoft.edgemac" => Some("/Applications/Microsoft Edge.app"),
        "com.brave.browser" => Some("/Applications/Brave Browser.app"),
        "com.brave.origin" | "com.brave.browser.origin" => Some("/Applications/Brave Origin.app"),
        "com.vivaldi.vivaldi" => Some("/Applications/Vivaldi.app"),
        "company.thebrowser.browser" => Some("/Applications/Arc.app"),
        "com.operasoftware.opera" => Some("/Applications/Opera.app"),
        "org.chromium.chromium" => Some("/Applications/Chromium.app"),
        "com.apple.safari" => Some("/Applications/Safari.app"),
        "org.mozilla.firefox" => Some("/Applications/Firefox.app"),
        _ => None,
    };
    known.map(PathBuf::from).filter(|p| p.is_dir())
}

#[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
pub fn detect_default_browser() -> Option<PathBuf> {
    use std::process::Command as StdCommand;

    let desktop_name = StdCommand::new("xdg-settings")
        .args(["get", "default-web-browser"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            StdCommand::new("xdg-mime")
                .args(["query", "default", "x-scheme-handler/https"])
                .output()
                .ok()
                .filter(|o| o.status.success())
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                .filter(|s| !s.is_empty())
        })?;

    let mut search_dirs: Vec<PathBuf> = Vec::new();
    if let Ok(xdg_home) = std::env::var("XDG_DATA_HOME") {
        if !xdg_home.trim().is_empty() {
            search_dirs.push(PathBuf::from(xdg_home).join("applications"));
        }
    } else if let Some(home) = dirs::home_dir() {
        search_dirs.push(home.join(".local/share/applications"));
        search_dirs.push(home.join(".local/share/flatpak/exports/share/applications"));
    }
    if let Ok(xdg_dirs) = std::env::var("XDG_DATA_DIRS") {
        for d in xdg_dirs.split(':').filter(|s| !s.trim().is_empty()) {
            search_dirs.push(PathBuf::from(d).join("applications"));
        }
    }
    search_dirs.push(PathBuf::from("/usr/local/share/applications"));
    search_dirs.push(PathBuf::from("/usr/share/applications"));
    search_dirs.push(PathBuf::from("/var/lib/flatpak/exports/share/applications"));

    for dir in search_dirs {
        let candidate = dir.join(&desktop_name);
        if let Ok(content) = std::fs::read_to_string(&candidate) {
            if let Some(bin) = parse_desktop_exec_bin(&content) {
                if let Some(resolved) = resolve_executable_in_path(&bin) {
                    return Some(resolved);
                }
            }
        }
    }
    None
}

#[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
fn resolve_executable_in_path(bin: &str) -> Option<PathBuf> {
    let p = PathBuf::from(bin);
    if p.is_absolute() {
        return p.is_file().then_some(p);
    }
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let cand = dir.join(bin);
        if cand.is_file() {
            return Some(cand);
        }
    }
    None
}

fn is_chromium_browser_exe(path: &Path) -> bool {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    [
        "msedge",
        "edge",
        "chrome",
        "chromium",
        "brave",
        "vivaldi",
        "opera",
        "arc",
        "thorium",
        "360chrome",
        "qqbrowser",
        "cent",
        "microsoft edge",
        "google chrome",
        "brave browser",
    ]
    .iter()
    .any(|k| stem.contains(k))
}

#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
fn parse_reg_sz_value(output: &str, name: &str) -> Option<String> {
    for line in output.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix(name) {
            if let Some(idx) = rest.find("REG_SZ") {
                let val = rest[idx + "REG_SZ".len()..].trim();
                if !val.is_empty() {
                    return Some(val.to_string());
                }
            }
        }
    }
    None
}

#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
fn parse_reg_default_value(output: &str) -> Option<String> {
    for line in output.lines() {
        let trimmed = line.trim();
        if let Some(idx) = trimmed.find("REG_SZ") {
            let val = trimmed[idx + "REG_SZ".len()..].trim();
            if !val.is_empty() {
                return Some(val.to_string());
            }
        }
        if let Some(idx) = trimmed.find("REG_EXPAND_SZ") {
            let val = trimmed[idx + "REG_EXPAND_SZ".len()..].trim();
            if !val.is_empty() {
                return Some(val.to_string());
            }
        }
    }
    None
}

#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
fn parse_command_exe(cmd: &str) -> Option<String> {
    let s = cmd.trim();
    if let Some(rest) = s.strip_prefix('"') {
        let end = rest.find('"')?;
        let exe = rest[..end].trim();
        if !exe.is_empty() {
            return Some(exe.to_string());
        }
        return None;
    }
    s.split_whitespace().next().map(|t| t.to_string())
}

#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
fn parse_macos_https_bundle_id(plist_json: &str) -> Option<String> {
    let val: Value = serde_json::from_str(plist_json).ok()?;
    let handlers = val.get("LSHandlers")?.as_array()?;
    for h in handlers {
        let scheme = h
            .get("LSHandlerURLScheme")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if scheme.eq_ignore_ascii_case("https") {
            if let Some(role) = h
                .get("LSHandlerRoleAll")
                .or_else(|| h.get("LSHandlerRoleViewer"))
                .and_then(|v| v.as_str())
            {
                if !role.trim().is_empty() {
                    return Some(role.trim().to_string());
                }
            }
        }
    }
    None
}

#[cfg_attr(
    not(any(all(not(target_os = "windows"), not(target_os = "macos")), test)),
    allow(dead_code)
)]
fn parse_desktop_exec_bin(desktop_content: &str) -> Option<String> {
    let mut in_entry = false;
    for line in desktop_content.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_entry = trimmed == "[Desktop Entry]";
            continue;
        }
        if !in_entry {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("Exec=") {
            let mut cmd = rest.trim();
            // Skip leading env wrapper like `env VAR=1 /usr/bin/google-chrome %U`
            if let Some(after_env) = cmd.strip_prefix("env ") {
                for tok in after_env.split_whitespace() {
                    if !tok.contains('=') {
                        return Some(tok.trim_matches('"').to_string());
                    }
                }
            }
            if let Some(quoted) = cmd.strip_prefix('"') {
                if let Some(end) = quoted.find('"') {
                    return Some(quoted[..end].to_string());
                }
            }
            cmd = cmd.split_whitespace().next().unwrap_or("");
            if !cmd.is_empty() {
                return Some(cmd.to_string());
            }
        }
    }
    None
}

fn resolve_custom_browser_path(raw: &str) -> Option<PathBuf> {
    let pb = PathBuf::from(raw.trim());
    if pb.is_file() {
        return Some(pb);
    }
    #[cfg(target_os = "macos")]
    if pb.is_dir() && pb.extension().and_then(|e| e.to_str()) == Some("app") {
        let info_plist = pb.join("Contents/Info.plist");
        if let Ok(exec_out) = std::process::Command::new("plutil")
            .args(["-extract", "CFBundleExecutable", "raw", "-o", "-"])
            .arg(&info_plist)
            .output()
        {
            if exec_out.status.success() {
                let exec_name = String::from_utf8_lossy(&exec_out.stdout).trim().to_string();
                if !exec_name.is_empty() {
                    let bin = pb.join("Contents/MacOS").join(exec_name);
                    if bin.is_file() {
                        return Some(bin);
                    }
                }
            }
        }
    }
    None
}

/// Resolves the browser to launch for automatic Cookie capture:
/// 1. User-configured custom path (if set)
/// 2. System default browser across Windows / macOS / Linux (if Chromium-based)
/// 3. Fallback to installed Chromium browsers on the current OS
pub fn find_chromium_browser(custom_path: Option<&str>) -> Option<PathBuf> {
    if let Some(p) = custom_path {
        let trimmed = p.trim();
        if !trimmed.is_empty() {
            if let Some(pb) = resolve_custom_browser_path(trimmed) {
                return Some(pb);
            }
        }
    }

    if let Some(default_exe) = detect_default_browser() {
        if is_chromium_browser_exe(&default_exe) {
            return Some(default_exe);
        }
    }

    #[cfg(target_os = "windows")]
    {
        let mut candidates: Vec<PathBuf> = vec![
            PathBuf::from(r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe"),
            PathBuf::from(r"C:\Program Files\Microsoft\Edge\Application\msedge.exe"),
            PathBuf::from(r"C:\Program Files\Google\Chrome\Application\chrome.exe"),
            PathBuf::from(r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe"),
            PathBuf::from(r"C:\Program Files\BraveSoftware\Brave-Browser\Application\brave.exe"),
            PathBuf::from(r"C:\Program Files\BraveSoftware\Brave-Origin\Application\brave.exe"),
            PathBuf::from(r"C:\Program Files\BraveSoftware\Brave-Origin\Application\brave-origin.exe"),
        ];
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            let base = PathBuf::from(local);
            candidates.push(base.join(r"Microsoft\Edge\Application\msedge.exe"));
            candidates.push(base.join(r"Google\Chrome\Application\chrome.exe"));
            candidates.push(base.join(r"BraveSoftware\Brave-Browser\Application\brave.exe"));
            candidates.push(base.join(r"BraveSoftware\Brave-Origin\Application\brave.exe"));
            candidates.push(base.join(r"BraveSoftware\Brave-Origin\Application\brave-origin.exe"));
            candidates.push(base.join(r"Vivaldi\Application\vivaldi.exe"));
        }
        candidates.into_iter().find(|p| p.is_file())
    }

    #[cfg(target_os = "macos")]
    {
        let candidates = [
            "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
            "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
            "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser",
            "/Applications/Brave Origin.app/Contents/MacOS/Brave Origin",
            "/Applications/Arc.app/Contents/MacOS/Arc",
            "/Applications/Vivaldi.app/Contents/MacOS/Vivaldi",
            "/Applications/Chromium.app/Contents/MacOS/Chromium",
        ];
        candidates
            .iter()
            .map(PathBuf::from)
            .find(|p| p.is_file())
    }

    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        let candidates = [
            "/usr/bin/google-chrome-stable",
            "/usr/bin/google-chrome",
            "/usr/bin/microsoft-edge-stable",
            "/usr/bin/microsoft-edge",
            "/usr/bin/brave-browser",
            "/usr/bin/brave-origin",
            "/usr/bin/vivaldi-stable",
            "/usr/bin/chromium",
            "/usr/bin/chromium-browser",
        ];
        candidates
            .iter()
            .map(PathBuf::from)
            .find(|p| p.is_file())
    }
}

/// Opens a URL using the OS native default browser (Windows / macOS / Linux).
pub fn open_in_system_default_browser(url: &str) {
    #[cfg(target_os = "windows")]
    {
        let _ = std::process::Command::new("cmd")
            .args(["/C", "start", "", url])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open")
            .arg(url)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        let _ = std::process::Command::new("xdg-open")
            .arg(url)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }
}

fn allocate_local_port() -> Result<u16> {
    let listener = TcpListener::bind("127.0.0.1:0").context("bind ephemeral loopback port")?;
    let port = listener.local_addr()?.port();
    drop(listener);
    Ok(port)
}

fn login_url(endpoint: Endpoint) -> &'static str {
    match endpoint {
        Endpoint::Cn => "https://leetcode.cn/accounts/login/",
        Endpoint::Com => "https://leetcode.com/accounts/login/",
    }
}

fn cookie_domain_matches(domain: &str, endpoint: Endpoint) -> bool {
    let d = domain.trim().trim_start_matches('.').to_ascii_lowercase();
    match endpoint {
        Endpoint::Cn => d == "leetcode.cn" || d.ends_with(".leetcode.cn"),
        Endpoint::Com => d == "leetcode.com" || d.ends_with(".leetcode.com"),
    }
}

/// Returns the isolated browser profile directory path for `endpoint` without creating it.
pub fn browser_profile_dir(endpoint: Endpoint) -> PathBuf {
    app_data_dir_path().join(match endpoint {
        Endpoint::Cn => "browser-auth-cn",
        Endpoint::Com => "browser-auth-com",
    })
}

/// Removes the isolated login browser profile directory for `endpoint` when signing out,
/// clearing any stored browser cookies and session state.
pub fn clear_browser_profile(endpoint: Endpoint) {
    clear_profile_at(&browser_profile_dir(endpoint));
}

fn clear_profile_at(dir: &Path) {
    if dir.exists() {
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// Distinguishes user-initiated cancellation from browser/CDP capture failures so callers
/// can offer a direct manual-Cookie fallback only when automatic capture failed.
#[derive(Debug)]
pub enum BrowserSignInError {
    Cancelled(String),
    CaptureFailed(String),
}

impl std::fmt::Display for BrowserSignInError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cancelled(msg) | Self::CaptureFailed(msg) => f.write_str(msg),
        }
    }
}

impl std::error::Error for BrowserSignInError {}

/// Launches the user's system default browser (when Chromium-based, or custom/fallback Chromium)
/// with an isolated profile & loopback CDP port directly to the official LeetCode login page,
/// waits for the user to finish signing in, automatically captures `LEETCODE_SESSION` & `csrftoken`,
/// verifies via GraphQL, and closes the login window cleanly.
pub async fn browser_interactive_sign_in(
    api: &LeetCodeApi,
    endpoint: Endpoint,
    custom_browser_path: Option<&str>,
    zh: bool,
) -> std::result::Result<UserSession, BrowserSignInError> {
    let custom_trimmed = custom_browser_path
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let browser = if let Some(custom) = custom_trimmed {
        match resolve_custom_browser_path(custom) {
            Some(b) => b,
            None => {
                return Err(BrowserSignInError::CaptureFailed(if zh {
                    format!(
                        "未找到设置的浏览器路径：{custom}。请检查插件设置中的「浏览器路径」，或改用「手动粘贴 Cookie」登录。"
                    )
                } else {
                    format!(
                        "Configured browser path not found: {custom}. Check Browser Path in settings or use Manual Cookie Paste."
                    )
                }));
            }
        }
    } else {
        match find_chromium_browser(None) {
            Some(b) => b,
            None => {
                open_in_system_default_browser(login_url(endpoint));
                return Err(BrowserSignInError::CaptureFailed(
                    if zh {
                        "已用系统默认浏览器打开登录页；该浏览器不支持自动回传 Cookie，请使用「手动粘贴 Cookie」登录。"
                    } else {
                        "Opened login page in your default browser; automatic Cookie capture requires a Chromium-based browser. Please use Manual Cookie Paste."
                    }
                    .to_string(),
                ));
            }
        }
    };

    let browser_name = browser
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("browser")
        .to_string();

    let port = allocate_local_port()
        .map_err(|e| BrowserSignInError::CaptureFailed(format!("{e:#}")))?;
    let _ = ensure_app_data_dir();
    let profile_dir = browser_profile_dir(endpoint);
    let profile_existed = profile_dir.exists();
    let _ = ensure_private_dir(&profile_dir);

    let mut cmd = Command::new(&browser);
    cmd.arg(format!("--remote-debugging-port={port}"))
        .arg(format!("--user-data-dir={}", profile_dir.display()))
        .arg("--no-first-run")
        .arg("--no-default-browser-check")
        .arg("--disable-default-apps")
        .arg("--no-service-autorun")
        .arg("--window-size=1024,760")
        .arg("--new-window")
        .arg(login_url(endpoint))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    let mut child = cmd.spawn().map_err(|e| {
        BrowserSignInError::CaptureFailed(if zh {
            format!("启动浏览器失败 ({browser_name}): {e}")
        } else {
            format!("Failed to launch browser ({browser_name}): {e}")
        })
    })?;

    let local_http = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(2))
        .build()
        .map_err(|e| BrowserSignInError::CaptureFailed(format!("{e:#}")))?;

    let closed_msg = if zh {
        "登录窗口已关闭，已取消登录"
    } else {
        "Login window closed; sign-in cancelled"
    };

    let version_url = format!("http://127.0.0.1:{port}/json/version");
    let mut ws_url: Option<String> = None;
    let mut launcher_exited = false;
    let mut post_exit_probes = 0u8;

    // Wait up to ~10s for CDP to come up. If the spawned executable exits early, probe a few
    // more times: launcher stubs (e.g. Store/wrapper builds) exit after spawning the real browser
    // with CDP alive, whereas single-instance handoff forwards to an existing window without CDP.
    for _ in 0..34 {
        if let Ok(resp) = local_http.get(&version_url).send().await {
            if let Ok(val) = resp.json::<Value>().await {
                if let Some(url) = val.get("webSocketDebuggerUrl").and_then(|v| v.as_str()) {
                    ws_url = Some(url.to_string());
                    break;
                }
            }
        }
        if !launcher_exited && matches!(child.try_wait(), Ok(Some(_))) {
            launcher_exited = true;
        }
        if launcher_exited {
            post_exit_probes += 1;
            if post_exit_probes >= 5 {
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }

    let ws_url = match ws_url {
        Some(u) => u,
        None => {
            if !launcher_exited {
                let _ = child.kill().await;
            }
            if !profile_existed {
                clear_profile_at(&profile_dir);
            }
            return Err(BrowserSignInError::CaptureFailed(if launcher_exited {
                if zh {
                    format!(
                        "{browser_name} 将窗口转交给了已运行的浏览器实例（未开启调试端口），无法自动抓取 Cookie。请先彻底关闭该浏览器后重试，或改用「手动粘贴 Cookie」登录。"
                    )
                } else {
                    format!(
                        "{browser_name} handed off to an already-running browser instance without a debugging port, so automatic Cookie capture cannot attach. Close all {browser_name} windows and retry, or use Manual Cookie Paste."
                    )
                }
            } else if zh {
                format!(
                    "10 秒内未能连接到 {browser_name} 的调试端口（CDP），该浏览器版本可能禁用了本地调试端口。请改用 Chrome/Edge 或使用「手动粘贴 Cookie」登录。"
                )
            } else {
                format!(
                    "Timed out (10s) connecting to {browser_name}'s local debugging port (CDP). This browser build may restrict remote debugging—try Chrome/Edge or use Manual Cookie Paste."
                )
            }));
        }
    };

    let (mut ws, _) = tokio_tungstenite::connect_async(&ws_url)
        .await
        .map_err(|e| {
            BrowserSignInError::CaptureFailed(if zh {
                format!("连接 {browser_name} 本地调试通道 (CDP WebSocket) 失败：{e}")
            } else {
                format!("Failed to connect to {browser_name} CDP WebSocket: {e}")
            })
        })?;

    let mut req_id: i64 = 1;
    let mut last_failed_session = String::new();
    let mut same_session_failures: u8 = 0;
    let mut saw_open_page = false;
    let ws_connected_at = tokio::time::Instant::now();
    let deadline = ws_connected_at + Duration::from_secs(300);

    let outcome: std::result::Result<UserSession, BrowserSignInError> = loop {
        if tokio::time::Instant::now() >= deadline {
            break Err(BrowserSignInError::CaptureFailed(if zh {
                "浏览器登录超时（5 分钟）未检测到有效力扣会话。请重试或改用「手动粘贴 Cookie」。"
                    .to_string()
            } else {
                "Browser sign-in timed out (5 min) without detecting an active LeetCode session. Retry or use Manual Cookie Paste."
                    .to_string()
            }));
        }
        if !launcher_exited && matches!(child.try_wait(), Ok(Some(_))) {
            break Err(BrowserSignInError::Cancelled(closed_msg.to_string()));
        }

        // Primary channel: Storage.getCookies; fallback channel: Network.getAllCookies
        // (covers Chromium/Brave privacy-partitioning builds where one API omits cookies).
        let (session_val, cookie_header) =
            match fetch_cdp_cookies(&mut ws, &mut req_id, endpoint).await {
                Ok(found) => found,
                Err(CdpPollError::Disconnected) => {
                    break Err(BrowserSignInError::Cancelled(closed_msg.to_string()));
                }
                Err(CdpPollError::Timeout) => {
                    if !launcher_exited && matches!(child.try_wait(), Ok(Some(_))) {
                        break Err(BrowserSignInError::Cancelled(closed_msg.to_string()));
                    }
                    if !cdp_has_open_page(&mut ws, &mut req_id).await
                        && (saw_open_page || ws_connected_at.elapsed() >= Duration::from_secs(4))
                    {
                        break Err(BrowserSignInError::Cancelled(closed_msg.to_string()));
                    }
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    continue;
                }
            };

        if session_val.is_empty() {
            if cdp_has_open_page(&mut ws, &mut req_id).await {
                saw_open_page = true;
            } else if saw_open_page || ws_connected_at.elapsed() >= Duration::from_secs(4) {
                // Covers Edge Startup Boost / macOS Dock / launcher stubs where the process stays
                // alive after the user closes the login window.
                break Err(BrowserSignInError::Cancelled(closed_msg.to_string()));
            }
        }

        if !session_val.is_empty() {
            if session_val != last_failed_session {
                last_failed_session.clear();
                same_session_failures = 0;
            }
            if same_session_failures < 3 {
                match api.sign_in_with_cookie(endpoint, &cookie_header, zh).await {
                    Ok(sess) => {
                        show_login_success_in_browser(&mut ws, &mut req_id, &sess, zh).await;
                        break Ok(sess);
                    }
                    Err(e) => {
                        last_failed_session = session_val;
                        same_session_failures += 1;
                        if same_session_failures >= 3 {
                            break Err(BrowserSignInError::CaptureFailed(if zh {
                                format!(
                                    "已检测到浏览器会话 Cookie，但验证力扣登录态连续失败：{e:#}"
                                )
                            } else {
                                format!(
                                    "Captured browser session Cookie, but LeetCode verification failed: {e:#}"
                                )
                            }));
                        }
                    }
                }
            }
        }

        tokio::time::sleep(Duration::from_millis(900)).await;
    };

    let close_msg = json!({ "id": req_id, "method": "Browser.close", "params": {} });
    let _ = ws.send(Message::Text(close_msg.to_string().into())).await;
    let _ = ws.close(None).await;

    if !launcher_exited {
        let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
        if let Ok(None) = child.try_wait() {
            let _ = child.kill().await;
            let _ = tokio::time::timeout(Duration::from_secs(1), child.wait()).await;
        }
    }

    // If the user closed/cancelled before signing in and no profile existed beforehand,
    // remove the freshly created empty profile directory immediately.
    if outcome.is_err() && !profile_existed {
        clear_profile_at(&profile_dir);
    }

    outcome
}

fn extract_leetcode_cookies(cookies: &[Value], endpoint: Endpoint) -> (String, String) {
    let mut session_val = String::new();
    let mut pairs: Vec<(String, String)> = Vec::new();
    for c in cookies {
        let domain = c.get("domain").and_then(|v| v.as_str()).unwrap_or("");
        if !cookie_domain_matches(domain, endpoint) {
            continue;
        }
        let name = c.get("name").and_then(|v| v.as_str()).unwrap_or("");
        let value = c.get("value").and_then(|v| v.as_str()).unwrap_or("");
        if name.is_empty() || value.is_empty() {
            continue;
        }
        if name.eq_ignore_ascii_case("LEETCODE_SESSION") {
            session_val = value.to_string();
        }
        pairs.push((name.to_string(), value.to_string()));
    }
    let header = pairs
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("; ");
    (session_val, header)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CdpPollError {
    Disconnected,
    Timeout,
}

async fn fetch_cdp_cookies<S>(
    ws: &mut S,
    req_id: &mut i64,
    endpoint: Endpoint,
) -> std::result::Result<(String, String), CdpPollError>
where
    S: SinkExt<Message>
        + StreamExt<Item = std::result::Result<Message, tokio_tungstenite::tungstenite::Error>>
        + Unpin,
{
    for method in ["Storage.getCookies", "Network.getAllCookies"] {
        let call_id = *req_id;
        *req_id += 1;
        let payload = json!({ "id": call_id, "method": method, "params": {} });
        ws.send(Message::Text(payload.to_string().into()))
            .await
            .map_err(|_| CdpPollError::Disconnected)?;
        let reply = read_cdp_reply_typed(ws, call_id).await?;
        if let Some(cookies) = reply
            .get("result")
            .and_then(|r| r.get("cookies"))
            .and_then(|c| c.as_array())
        {
            let found = extract_leetcode_cookies(cookies, endpoint);
            if !found.0.is_empty() {
                return Ok(found);
            }
        }
    }
    Ok((String::new(), String::new()))
}

async fn cdp_has_open_page<S>(ws: &mut S, req_id: &mut i64) -> bool
where
    S: SinkExt<Message>
        + StreamExt<Item = std::result::Result<Message, tokio_tungstenite::tungstenite::Error>>
        + Unpin,
{
    let id = *req_id;
    *req_id += 1;
    let payload = json!({ "id": id, "method": "Target.getTargets", "params": {} });
    if ws.send(Message::Text(payload.to_string().into())).await.is_err() {
        return false;
    }
    let Ok(reply) = read_cdp_reply(ws, id).await else {
        return false;
    };
    reply
        .get("result")
        .and_then(|r| r.get("targetInfos"))
        .and_then(|a| a.as_array())
        .map(|arr| {
            arr.iter()
                .any(|t| t.get("type").and_then(|v| v.as_str()) == Some("page"))
        })
        .unwrap_or(false)
}

async fn show_login_success_in_browser<S>(
    ws: &mut S,
    req_id: &mut i64,
    sess: &UserSession,
    zh: bool,
) where
    S: SinkExt<Message>
        + StreamExt<Item = std::result::Result<Message, tokio_tungstenite::tungstenite::Error>>
        + Unpin,
{
    // 1. Find active page target via browser-level CDP
    let id1 = *req_id;
    *req_id += 1;
    let _ = ws
        .send(Message::Text(
            json!({ "id": id1, "method": "Target.getTargets", "params": {} })
                .to_string()
                .into(),
        ))
        .await;
    let Ok(targets_reply) = read_cdp_reply(ws, id1).await else {
        return;
    };
    let Some(target_id) = targets_reply
        .get("result")
        .and_then(|r| r.get("targetInfos"))
        .and_then(|a| a.as_array())
        .and_then(|arr| {
            arr.iter()
                .find(|t| t.get("type").and_then(|v| v.as_str()) == Some("page"))
                .and_then(|t| t.get("targetId").and_then(|v| v.as_str()))
                .map(|s| s.to_string())
        })
    else {
        return;
    };

    // 2. Attach to page target (flat session)
    let id2 = *req_id;
    *req_id += 1;
    let _ = ws
        .send(Message::Text(
            json!({
                "id": id2,
                "method": "Target.attachToTarget",
                "params": { "targetId": target_id, "flatten": true }
            })
            .to_string()
            .into(),
        ))
        .await;
    let Ok(attach_reply) = read_cdp_reply(ws, id2).await else {
        return;
    };
    let Some(session_id) = attach_reply
        .get("result")
        .and_then(|r| r.get("sessionId"))
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
    else {
        return;
    };

    // 3. Render a clean dark-mode confirmation banner directly inside the browser window
    let safe_user = html_escape::encode_text(&sess.username);
    let site_label = sess.endpoint.display_name_for(zh);
    let (html_lang, page_title, heading, sub_msg) = if zh {
        (
            "zh-CN",
            "Winc LeetCode 登录成功",
            "登录成功",
            "已自动同步至 Winc，窗口即将关闭…",
        )
    } else {
        (
            "en",
            "Winc LeetCode Signed In",
            "Signed In",
            "Synced to Winc automatically, closing window…",
        )
    };
    let html = format!(
        r#"<!doctype html><html lang="{html_lang}"><head><meta charset="utf-8"><title>{page_title}</title><style>body{{margin:0;height:100vh;display:flex;align-items:center;justify-content:center;background:#111318;color:#e6edf3;font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',sans-serif}}.card{{background:#1b1f27;border:1px solid #2e3440;border-radius:14px;padding:36px 44px;text-align:center;box-shadow:0 16px 40px rgba(0,0,0,.45)}}.ok{{width:56px;height:56px;border-radius:50%;background:rgba(46,160,67,.18);color:#3fb950;display:flex;align-items:center;justify-content:center;font-size:30px;margin:0 auto 16px}}h1{{margin:0 0 8px;font-size:22px;font-weight:600}}.user{{color:#3fb950;font-size:17px;font-weight:600;margin-bottom:8px}}.sub{{color:#8b949e;font-size:13px}}</style></head><body><div class="card"><div class="ok">✓</div><h1>{heading}</h1><div class="user">{safe_user}</div><div class="sub">{site_label} · {sub_msg}</div></div></body></html>"#
    );
    let encoded = percent_encode_utf8(&html);
    let data_url = format!("data:text/html;charset=utf-8,{encoded}");

    let id3 = *req_id;
    *req_id += 1;
    let _ = ws
        .send(Message::Text(
            json!({
                "id": id3,
                "sessionId": session_id,
                "method": "Page.navigate",
                "params": { "url": data_url }
            })
            .to_string()
            .into(),
        ))
        .await;
    let _ = read_cdp_reply(ws, id3).await;
    tokio::time::sleep(Duration::from_millis(1600)).await;
}

fn percent_encode_utf8(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 2);
    for b in input.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*b as char);
            }
            _ => {
                out.push_str(&format!("%{:02X}", b));
            }
        }
    }
    out
}

async fn read_cdp_reply_typed<S>(
    ws: &mut S,
    target_id: i64,
) -> std::result::Result<Value, CdpPollError>
where
    S: StreamExt<Item = std::result::Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin,
{
    let timeout = tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(item) = ws.next().await {
            let msg = item.map_err(|_| CdpPollError::Disconnected)?;
            if let Message::Text(txt) = msg {
                if let Ok(val) = serde_json::from_str::<Value>(&txt) {
                    if val.get("id").and_then(|v| v.as_i64()) == Some(target_id) {
                        return Ok(val);
                    }
                }
            } else if matches!(msg, Message::Close(_)) {
                return Err(CdpPollError::Disconnected);
            }
        }
        Err(CdpPollError::Disconnected)
    })
    .await;

    match timeout {
        Ok(res) => res,
        Err(_) => Err(CdpPollError::Timeout),
    }
}

async fn read_cdp_reply<S>(ws: &mut S, target_id: i64) -> Result<Value>
where
    S: StreamExt<Item = std::result::Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin,
{
    read_cdp_reply_typed(ws, target_id).await.map_err(|e| match e {
        CdpPollError::Disconnected => anyhow!("CDP socket closed"),
        CdpPollError::Timeout => anyhow!("CDP reply timed out"),
    })
}

pub async fn self_test_browser_cdp() -> Result<String> {
    let browser = find_chromium_browser(None).ok_or_else(|| anyhow!("No Chromium browser found"))?;
    let port = allocate_local_port()?;
    let temp_dir = std::env::temp_dir().join(format!("winc_lc_cdp_test_{port}"));
    let _ = std::fs::create_dir_all(&temp_dir);

    let mut child = Command::new(&browser)
        .arg(format!("--remote-debugging-port={port}"))
        .arg(format!("--user-data-dir={}", temp_dir.display()))
        .arg("--headless=new")
        .arg("--no-first-run")
        .arg("--no-default-browser-check")
        .arg("about:blank")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;

    let local_http = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(3))
        .build()?;

    let version_url = format!("http://127.0.0.1:{port}/json/version");
    let mut ws_url = None;
    let mut browser_ver = String::new();
    for _ in 0..40 {
        if let Ok(resp) = local_http.get(&version_url).send().await {
            if let Ok(val) = resp.json::<Value>().await {
                browser_ver = val
                    .get("Browser")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Chromium")
                    .to_string();
                if let Some(u) = val.get("webSocketDebuggerUrl").and_then(|v| v.as_str()) {
                    ws_url = Some(u.to_string());
                    break;
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }

    let result = if let Some(u) = ws_url {
        let (mut ws, _) = tokio_tungstenite::connect_async(&u).await?;
        ws.send(Message::Text(
            json!({ "id": 1, "method": "Storage.getCookies", "params": {} })
                .to_string()
                .into(),
        ))
        .await?;
        let reply = read_cdp_reply(&mut ws, 1).await?;
        let ok = reply
            .get("result")
            .and_then(|r| r.get("cookies"))
            .and_then(|c| c.as_array())
            .is_some();
        let _ = ws
            .send(Message::Text(
                json!({ "id": 2, "method": "Browser.close", "params": {} })
                    .to_string()
                    .into(),
            ))
            .await;
        let _ = ws.close(None).await;
        if ok {
            Ok(format!("CDP Storage.getCookies OK ({browser_ver})"))
        } else {
            Err(anyhow!("Unexpected CDP reply: {reply}"))
        }
    } else {
        Err(anyhow!("CDP did not become ready"))
    };

    let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
    if let Ok(None) = child.try_wait() {
        let _ = child.kill().await;
    }
    let _ = std::fs::remove_dir_all(&temp_dir);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_windows_quoted_browser_command() {
        let cmd = r#""C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe" --single-argument %1"#;
        assert_eq!(
            parse_command_exe(cmd).as_deref(),
            Some(r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe")
        );
    }

    #[test]
    fn parses_windows_registry_browser_values() {
        let prog_out = "\nHKEY_CURRENT_USER\\...\\UserChoiceLatest\\ProgId\n    ProgId    REG_SZ    ChromeHTML\n";
        assert_eq!(
            parse_reg_sz_value(prog_out, "ProgId").as_deref(),
            Some("ChromeHTML")
        );

        let cmd_out = "\nHKEY_CLASSES_ROOT\\ChromeHTML\\shell\\open\\command\n    (Default)    REG_SZ    \"C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe\" -- \"%1\"\n";
        assert_eq!(
            parse_reg_default_value(cmd_out).as_deref(),
            Some(r#""C:\Program Files\Google\Chrome\Application\chrome.exe" -- "%1""#)
        );

        let expand_out = "    (Default)    REG_EXPAND_SZ    \"%ProgramFiles%\\Chrome\\chrome.exe\" \"%1\"\n";
        assert_eq!(
            parse_reg_default_value(expand_out).as_deref(),
            Some(r#""%ProgramFiles%\Chrome\chrome.exe" "%1""#)
        );
    }

    #[test]
    fn parses_macos_launchservices_https_bundle() {
        let plist_json = r#"{
            "LSHandlers": [
                {"LSHandlerURLScheme": "mailto", "LSHandlerRoleAll": "com.apple.mail"},
                {"LSHandlerURLScheme": "https", "LSHandlerRoleAll": "com.google.chrome"}
            ]
        }"#;
        assert_eq!(
            parse_macos_https_bundle_id(plist_json).as_deref(),
            Some("com.google.chrome")
        );
    }

    #[test]
    fn parses_linux_desktop_exec_binary() {
        let desktop = "[Desktop Entry]\nName=Google Chrome\nExec=/usr/bin/google-chrome-stable %U\nType=Application\n";
        assert_eq!(
            parse_desktop_exec_bin(desktop).as_deref(),
            Some("/usr/bin/google-chrome-stable")
        );

        let env_desktop = "[Desktop Entry]\nExec=env WAYLAND_DISPLAY=1 brave-browser %U\n";
        assert_eq!(
            parse_desktop_exec_bin(env_desktop).as_deref(),
            Some("brave-browser")
        );
    }

    #[test]
    fn recognizes_chromium_browsers_cross_platform() {
        assert!(is_chromium_browser_exe(Path::new(r"C:\Program Files\Google\Chrome\Application\chrome.exe")));
        assert!(is_chromium_browser_exe(Path::new(r"C:\Program Files\BraveSoftware\Brave-Origin\Application\brave.exe")));
        assert!(is_chromium_browser_exe(Path::new(r"C:\Program Files\BraveSoftware\Brave-Origin\Application\brave-origin.exe")));
        assert!(is_chromium_browser_exe(Path::new("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome")));
        assert!(is_chromium_browser_exe(Path::new("/Applications/Arc.app/Contents/MacOS/Arc")));
        assert!(is_chromium_browser_exe(Path::new("/usr/bin/brave-browser")));
        assert!(!is_chromium_browser_exe(Path::new("/usr/bin/firefox")));
        assert!(!is_chromium_browser_exe(Path::new("/Applications/Safari.app/Contents/MacOS/Safari")));
    }

    #[test]
    fn extracts_site_scoped_cookies_from_cdp_reply() {
        let cookies = vec![
            json!({"domain": ".leetcode.com", "name": "LEETCODE_SESSION", "value": "com_tok"}),
            json!({"domain": ".leetcode.cn", "name": "LEETCODE_SESSION", "value": "cn_tok"}),
            json!({"domain": "leetcode.cn", "name": "csrftoken", "value": "cn_csrf"}),
        ];
        let (cn_sess, cn_header) = extract_leetcode_cookies(&cookies, Endpoint::Cn);
        assert_eq!(cn_sess, "cn_tok");
        assert!(cn_header.contains("LEETCODE_SESSION=cn_tok"));
        assert!(cn_header.contains("csrftoken=cn_csrf"));
        assert!(!cn_header.contains("com_tok"));

        let (com_sess, com_header) = extract_leetcode_cookies(&cookies, Endpoint::Com);
        assert_eq!(com_sess, "com_tok");
        assert!(!com_header.contains("cn_tok"));
    }

    #[tokio::test]
    async fn missing_custom_browser_path_fails_explicitly_without_silent_fallback() {
        let api = LeetCodeApi::new().unwrap();
        let res = browser_interactive_sign_in(
            &api,
            Endpoint::Cn,
            Some("/nonexistent/winc-leetcode-browser-xyz"),
            false,
        )
        .await;
        match res {
            Err(BrowserSignInError::CaptureFailed(msg)) => {
                assert!(msg.contains("Configured browser path not found"));
            }
            other => panic!("expected CaptureFailed for missing custom path, got {other:?}"),
        }
    }

    #[test]
    fn clears_browser_profile_directory_on_sign_out() {
        let dir = std::env::temp_dir().join(format!("winc_lc_profile_test_{}", std::process::id()));
        let nested = dir.join("Default");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(nested.join("Cookies"), b"dummy").unwrap();
        assert!(dir.exists());

        clear_profile_at(&dir);
        assert!(!dir.exists());
    }
}
