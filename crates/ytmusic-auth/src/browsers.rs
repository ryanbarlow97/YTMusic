//! Cross-platform browser detection and cookie import (pure-Rust Gecko SQLite + yt-dlp Chromium).

use crate::AuthError;
use crate::cookies::AuthCookies;
use directories::BaseDirs;
use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

const YOUTUBE_MUSIC_URL: &str = "https://music.youtube.com";
static TEMP_DIR_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Supported desktop web browsers for session cookie import.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BrowserKind {
    Firefox,
    Zen,
    LibreWolf,
    Floorp,
    Chrome,
    Chromium,
    Brave,
    Edge,
    Vivaldi,
    Opera,
}

impl BrowserKind {
    /// Returns `true` for Gecko-based browsers whose cookies can be read directly from `cookies.sqlite`.
    pub fn is_gecko(self) -> bool {
        matches!(
            self,
            Self::Firefox | Self::Zen | Self::LibreWolf | Self::Floorp
        )
    }

    /// Human-friendly display name for UI labels.
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Firefox => "Firefox",
            Self::Zen => "Zen Browser",
            Self::LibreWolf => "LibreWolf",
            Self::Floorp => "Floorp",
            Self::Chrome => "Google Chrome",
            Self::Chromium => "Chromium",
            Self::Brave => "Brave",
            Self::Edge => "Microsoft Edge",
            Self::Vivaldi => "Vivaldi",
            Self::Opera => "Opera",
        }
    }

    /// Identifier accepted by `yt-dlp --cookies-from-browser`.
    pub fn ytdlp_browser_name(self) -> &'static str {
        match self {
            Self::Firefox | Self::Zen | Self::LibreWolf | Self::Floorp => "firefox",
            Self::Chrome => "chrome",
            Self::Chromium => "chromium",
            Self::Brave => "brave",
            Self::Edge => "edge",
            Self::Vivaldi => "vivaldi",
            Self::Opera => "opera",
        }
    }
}

/// A detected local browser installation or profile eligible for cookie import.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectedBrowser {
    pub kind: BrowserKind,
    pub label: String,
    pub profile_name: Option<String>,
    pub profile_path: Option<PathBuf>,
    pub uses_ytdlp: bool,
}

/// Scan standard OS profile locations for installed Gecko and Chromium-family browsers.
pub fn detect_available_browsers() -> Vec<DetectedBrowser> {
    let Some(base_dirs) = BaseDirs::new() else {
        return Vec::new();
    };

    let mut detected = Vec::new();
    let mut seen_paths: HashSet<PathBuf> = HashSet::new();

    for (kind, roots) in gecko_browser_roots(&base_dirs) {
        for root in roots {
            if !root.is_dir() {
                continue;
            }
            discover_gecko_profiles(kind, &root, &mut seen_paths, &mut detected);
        }
    }

    for (kind, roots) in chromium_browser_roots(&base_dirs) {
        for root in roots {
            if !root.is_dir() {
                continue;
            }
            discover_chromium_profiles(kind, &root, &mut seen_paths, &mut detected);
        }
    }

    detected
}

/// Read YouTube/Google session cookies directly from a Gecko `cookies.sqlite` database in pure Rust.
///
/// Copies `cookies.sqlite` along with optional `-wal` and `-shm` sidecar files to a private temporary
/// directory before opening so running browsers holding SQLite locks never fail with `SQLITE_BUSY`.
/// All temporary copies are automatically removed before returning.
pub fn import_from_gecko_sqlite(cookies_sqlite: &Path) -> Result<AuthCookies, AuthError> {
    let source_db = if cookies_sqlite.is_dir() {
        cookies_sqlite.join("cookies.sqlite")
    } else {
        cookies_sqlite.to_path_buf()
    };

    if !source_db.is_file() {
        return Err(AuthError::BrowserNotFound(format!(
            "Gecko cookie database not found at {}",
            source_db.display()
        )));
    }

    let temp_dir = TempDirGuard::new("ytmusic-auth-gecko")?;
    let temp_db = temp_dir.path().join("cookies.sqlite");
    fs::copy(&source_db, &temp_db)?;

    let mut copied_wal = false;
    for suffix in ["-wal", "-shm"] {
        let sidecar_src = append_os_suffix(&source_db, suffix);
        let sidecar_dst = append_os_suffix(&temp_db, suffix);
        match fs::copy(&sidecar_src, &sidecar_dst) {
            Ok(_) => {
                if suffix == "-wal" {
                    copied_wal = true;
                }
            }
            Err(err) if err.kind() == ErrorKind::NotFound => {}
            Err(err) => {
                tracing::debug!(
                    "skipping optional SQLite sidecar {}: {err}",
                    sidecar_src.display()
                );
            }
        }
    }

    let rows = match query_gecko_moz_cookies(
        &temp_db,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    ) {
        Ok(rows) => rows,
        Err(read_only_err) if copied_wal => {
            // Live Gecko browsers commonly use WAL mode; if SQLite requires recovering the copied
            // WAL index on our isolated temporary copy, retry read-write on the temp file only.
            tracing::debug!(
                "read-only open of WAL temp copy failed ({read_only_err}); retrying on isolated temp copy"
            );
            query_gecko_moz_cookies(
                &temp_db,
                OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
            )?
        }
        Err(err) => return Err(AuthError::Sqlite(err)),
    };

    AuthCookies::from_domain_cookies(
        rows.iter()
            .map(|(host, name, value)| (Some(host.as_str()), name.as_str(), value.as_str())),
    )
}

/// Import Google / YouTube Music session cookies from a detected browser profile.
///
/// - For Gecko browsers with a `profile_path`, reads `cookies.sqlite` directly without spawning a subprocess.
/// - For Chromium-family browsers, invokes `yt-dlp --cookies-from-browser <name> --cookies <tmp> --skip-download https://music.youtube.com`,
///   parses the exported Netscape cookie file, and deletes the temporary file immediately.
pub async fn import_from_browser(
    browser: &DetectedBrowser,
    ytdlp_path: Option<&Path>,
) -> Result<AuthCookies, AuthError> {
    if browser.kind.is_gecko() && !browser.uses_ytdlp {
        let profile_path = browser.profile_path.clone().ok_or_else(|| {
            AuthError::BrowserNotFound(format!(
                "no profile directory configured for {}",
                browser.label
            ))
        })?;
        return tokio::task::spawn_blocking(move || import_from_gecko_sqlite(&profile_path))
            .await
            .map_err(|err| AuthError::Io(std::io::Error::other(err.to_string())))?;
    }

    let ytdlp_bin = resolve_ytdlp_executable(ytdlp_path)?;
    let temp_dir = TempDirGuard::new("ytmusic-auth-ytdlp")?;
    let cookies_file = temp_dir.path().join("cookies.txt");

    let browser_spec = build_ytdlp_browser_spec(browser);

    let mut ytdlp = tokio::process::Command::new(&ytdlp_bin);
    #[cfg(windows)]
    ytdlp.creation_flags(crate::CREATE_NO_WINDOW);
    let output = ytdlp
        .arg("--cookies-from-browser")
        .arg(&browser_spec)
        .arg("--cookies")
        .arg(&cookies_file)
        .arg("--skip-download")
        .arg(YOUTUBE_MUSIC_URL)
        .output()
        .await
        .map_err(|err| {
            AuthError::ExternalTool(format!(
                "failed to execute yt-dlp ({}): {err}",
                ytdlp_bin.display()
            ))
        })?;

    // yt-dlp writes the cookie jar before exiting even if the homepage URL itself is not a
    // downloadable media item, so check the exported Netscape file first.
    let read_result = fs::read_to_string(&cookies_file);
    let _ = fs::remove_file(&cookies_file);

    match read_result {
        Ok(contents) if !contents.trim().is_empty() => match AuthCookies::parse_any(&contents) {
            Ok(cookies) => Ok(cookies),
            Err(AuthError::MissingAuthCookie) => Err(AuthError::MissingAuthCookie),
            Err(parse_err) if !output.status.success() => {
                let stderr = String::from_utf8_lossy(&output.stderr);
                Err(AuthError::ExternalTool(format!(
                    "yt-dlp cookie export failed ({}): {}",
                    output.status,
                    summarize_stderr(&stderr, &parse_err.to_string())
                )))
            }
            Err(parse_err) => Err(parse_err),
        },
        _ => {
            let stderr = String::from_utf8_lossy(&output.stderr);
            Err(AuthError::ExternalTool(format!(
                "yt-dlp did not export any cookies for {}: {}",
                browser.label,
                summarize_stderr(&stderr, "no cookies written")
            )))
        }
    }
}

fn query_gecko_moz_cookies(
    db_path: &Path,
    flags: OpenFlags,
) -> Result<Vec<(String, String, String)>, rusqlite::Error> {
    let conn = Connection::open_with_flags(db_path, flags)?;
    let mut stmt = conn.prepare(
        "SELECT host, name, value FROM moz_cookies WHERE host LIKE '%youtube.com' OR host LIKE '%google.com'",
    )?;
    let rows = stmt.query_map([], |row| {
        let host: String = row.get(0)?;
        let name: String = row.get(1)?;
        let value: String = row.get(2)?;
        Ok((host, name, value))
    })?;

    let mut result = Vec::new();
    for row in rows {
        result.push(row?);
    }
    Ok(result)
}

fn build_ytdlp_browser_spec(browser: &DetectedBrowser) -> String {
    let name = browser.kind.ytdlp_browser_name();
    match browser.profile_name.as_deref() {
        Some(profile) if !profile.is_empty() && !profile.eq_ignore_ascii_case("Default") => {
            format!("{name}:{profile}")
        }
        _ => name.to_owned(),
    }
}

fn resolve_ytdlp_executable(explicit: Option<&Path>) -> Result<PathBuf, AuthError> {
    if let Some(path) = explicit {
        if path.is_file() {
            return Ok(path.to_path_buf());
        }
        return Err(AuthError::ExternalTool(format!(
            "yt-dlp executable not found at {}",
            path.display()
        )));
    }

    if let Some(found) = find_in_path(ytdlp_binary_names()) {
        return Ok(found);
    }

    if let Ok(app_paths) = ytmusic_core::AppPaths::resolve() {
        for bin_name in ytdlp_binary_names() {
            let candidate = app_paths.bin_dir().join(bin_name);
            if candidate.is_file() {
                return Ok(candidate);
            }
        }
    }

    Err(AuthError::ExternalTool(
        "yt-dlp was not found in PATH or the application bin directory; install yt-dlp to import cookies from Chromium-based browsers".into(),
    ))
}

fn ytdlp_binary_names() -> &'static [&'static str] {
    #[cfg(target_os = "windows")]
    {
        &["yt-dlp.exe", "yt-dlp.cmd", "yt-dlp.bat", "yt-dlp"]
    }
    #[cfg(not(target_os = "windows"))]
    {
        &["yt-dlp"]
    }
}

fn find_in_path(names: &[&str]) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        for name in names {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn summarize_stderr(stderr: &str, fallback: &str) -> String {
    let trimmed = stderr.trim();
    if trimmed.is_empty() {
        return fallback.to_owned();
    }
    trimmed
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .unwrap_or(fallback)
        .trim()
        .to_owned()
}

fn append_os_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut os: OsString = path.as_os_str().to_os_string();
    os.push(suffix);
    PathBuf::from(os)
}

fn canonical_or_owned(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn discover_gecko_profiles(
    kind: BrowserKind,
    root: &Path,
    seen_paths: &mut HashSet<PathBuf>,
    out: &mut Vec<DetectedBrowser>,
) {
    let ini_profiles = parse_gecko_profiles_ini(root);
    let mut candidates: Vec<(PathBuf, Option<String>, bool)> = Vec::new();

    for entry in ini_profiles {
        if entry.path.join("cookies.sqlite").is_file() {
            candidates.push((entry.path, entry.name, entry.is_default));
        }
    }

    // Also scan direct children and `Profiles/` children in case `profiles.ini` is missing or incomplete.
    let search_dirs = [root.to_path_buf(), root.join("Profiles")];
    for dir in search_dirs {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() && path.join("cookies.sqlite").is_file() {
                candidates.push((path, None, false));
            }
        }
    }

    // Present default profiles first.
    candidates.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.0.cmp(&b.0)));

    for (profile_dir, ini_name, _) in candidates {
        let key = canonical_or_owned(&profile_dir);
        if !seen_paths.insert(key) {
            continue;
        }

        let dir_name = profile_dir
            .file_name()
            .and_then(|n| n.to_str())
            .map(ToOwned::to_owned);
        let display_profile =
            ini_name.or_else(|| dir_name.as_deref().map(clean_gecko_profile_name));
        let label = match &display_profile {
            Some(name) if !name.is_empty() => format!("{} ({name})", kind.display_name()),
            _ => kind.display_name().to_owned(),
        };

        out.push(DetectedBrowser {
            kind,
            label,
            profile_name: display_profile.or(dir_name),
            profile_path: Some(profile_dir),
            uses_ytdlp: false,
        });
    }
}

struct GeckoIniProfile {
    name: Option<String>,
    path: PathBuf,
    is_default: bool,
}

fn parse_gecko_profiles_ini(root: &Path) -> Vec<GeckoIniProfile> {
    let Ok(raw) = fs::read_to_string(root.join("profiles.ini")) else {
        return Vec::new();
    };

    let mut profiles = Vec::new();
    let mut in_profile_section = false;
    let mut name: Option<String> = None;
    let mut path_str: Option<String> = None;
    let mut is_relative = true;
    let mut is_default = false;

    let flush = |profiles: &mut Vec<GeckoIniProfile>,
                 name: &mut Option<String>,
                 path_str: &mut Option<String>,
                 is_relative: &mut bool,
                 is_default: &mut bool| {
        if let Some(p) = path_str.take() {
            let resolved = if *is_relative {
                root.join(&p)
            } else {
                PathBuf::from(&p)
            };
            profiles.push(GeckoIniProfile {
                name: name.take(),
                path: resolved,
                is_default: *is_default,
            });
        } else {
            *name = None;
        }
        *is_relative = true;
        *is_default = false;
    };

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with(';') {
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            if in_profile_section {
                flush(
                    &mut profiles,
                    &mut name,
                    &mut path_str,
                    &mut is_relative,
                    &mut is_default,
                );
            }
            let section = &trimmed[1..trimmed.len() - 1];
            in_profile_section = section.starts_with("Profile");
            continue;
        }

        if !in_profile_section {
            continue;
        }

        if let Some((key, value)) = trimmed.split_once('=') {
            let key = key.trim();
            let value = value.trim();
            match key {
                "Name" if !value.is_empty() => name = Some(value.to_owned()),
                "Path" if !value.is_empty() => path_str = Some(value.to_owned()),
                "IsRelative" => is_relative = value != "0",
                "Default" => is_default = value == "1",
                _ => {}
            }
        }
    }

    if in_profile_section {
        flush(
            &mut profiles,
            &mut name,
            &mut path_str,
            &mut is_relative,
            &mut is_default,
        );
    }

    profiles
}

fn clean_gecko_profile_name(folder_name: &str) -> String {
    match folder_name.split_once('.') {
        Some((prefix, rest)) if prefix.len() == 8 && !rest.is_empty() => rest.to_owned(),
        _ => folder_name.to_owned(),
    }
}

fn discover_chromium_profiles(
    kind: BrowserKind,
    root: &Path,
    seen_paths: &mut HashSet<PathBuf>,
    out: &mut Vec<DetectedBrowser>,
) {
    let display_names = read_chromium_local_state_names(root);
    let mut found_subdirs = false;

    let mut subdirs: Vec<(String, PathBuf)> = Vec::new();
    if let Ok(entries) = fs::read_dir(root) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if (name == "Default" || name.starts_with("Profile "))
                && looks_like_chromium_profile_dir(&path)
            {
                subdirs.push((name.to_owned(), path));
            }
        }
    }

    // Put `Default` first, then sorted `Profile N` entries.
    subdirs.sort_by(|(a, _), (b, _)| {
        let a_default = a == "Default";
        let b_default = b == "Default";
        b_default.cmp(&a_default).then_with(|| a.cmp(b))
    });

    for (dir_name, profile_dir) in subdirs {
        found_subdirs = true;
        let key = canonical_or_owned(&profile_dir);
        if !seen_paths.insert(key) {
            continue;
        }
        let nice_name = display_names
            .get(&dir_name)
            .cloned()
            .unwrap_or_else(|| dir_name.clone());
        let label = format!("{} ({nice_name})", kind.display_name());
        out.push(DetectedBrowser {
            kind,
            label,
            profile_name: Some(dir_name),
            profile_path: Some(profile_dir),
            uses_ytdlp: true,
        });
    }

    // Opera (and single-profile Chromium setups) store cookie databases directly inside the root directory.
    if !found_subdirs && looks_like_chromium_profile_dir(root) {
        let key = canonical_or_owned(root);
        if seen_paths.insert(key) {
            out.push(DetectedBrowser {
                kind,
                label: kind.display_name().to_owned(),
                profile_name: None,
                profile_path: Some(root.to_path_buf()),
                uses_ytdlp: true,
            });
        }
    }
}

fn looks_like_chromium_profile_dir(dir: &Path) -> bool {
    dir.join("Cookies").is_file()
        || dir.join("Network").join("Cookies").is_file()
        || dir.join("Preferences").is_file()
}

fn read_chromium_local_state_names(root: &Path) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let Ok(raw) = fs::read_to_string(root.join("Local State")) else {
        return map;
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return map;
    };
    let Some(cache) = value
        .get("profile")
        .and_then(|p| p.get("info_cache"))
        .and_then(|c| c.as_object())
    else {
        return map;
    };

    for (dir_name, info) in cache {
        if let Some(display) = info.get("name").and_then(|n| n.as_str()) {
            let trimmed = display.trim();
            if !trimmed.is_empty() {
                map.insert(dir_name.clone(), trimmed.to_owned());
            }
        }
    }

    map
}

fn gecko_browser_roots(base_dirs: &BaseDirs) -> Vec<(BrowserKind, Vec<PathBuf>)> {
    #[cfg(target_os = "linux")]
    {
        let home = base_dirs.home_dir();
        vec![
            (
                BrowserKind::Firefox,
                vec![
                    home.join(".mozilla/firefox"),
                    home.join(".var/app/org.mozilla.firefox/.mozilla/firefox"),
                    home.join("snap/firefox/common/.mozilla/firefox"),
                ],
            ),
            (
                BrowserKind::Zen,
                vec![
                    home.join(".zen"),
                    home.join(".var/app/app.zen_browser.zen/.zen"),
                    home.join(".var/app/io.github.zen_browser.zen/.zen"),
                ],
            ),
            (
                BrowserKind::LibreWolf,
                vec![
                    home.join(".librewolf"),
                    home.join(".var/app/io.gitlab.librewolf-community/.librewolf"),
                ],
            ),
            (
                BrowserKind::Floorp,
                vec![
                    home.join(".floorp"),
                    home.join(".var/app/one.ablaze.floorp/.floorp"),
                ],
            ),
        ]
    }

    #[cfg(target_os = "macos")]
    {
        let app_support = base_dirs.data_dir();
        vec![
            (BrowserKind::Firefox, vec![app_support.join("Firefox")]),
            (BrowserKind::Zen, vec![app_support.join("zen")]),
            (BrowserKind::LibreWolf, vec![app_support.join("LibreWolf")]),
            (BrowserKind::Floorp, vec![app_support.join("Floorp")]),
        ]
    }

    #[cfg(target_os = "windows")]
    {
        let roaming = base_dirs.data_dir();
        vec![
            (
                BrowserKind::Firefox,
                vec![roaming.join("Mozilla").join("Firefox")],
            ),
            (BrowserKind::Zen, vec![roaming.join("zen")]),
            (BrowserKind::LibreWolf, vec![roaming.join("librewolf")]),
            (BrowserKind::Floorp, vec![roaming.join("Floorp")]),
        ]
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        let _ = base_dirs;
        Vec::new()
    }
}

fn chromium_browser_roots(base_dirs: &BaseDirs) -> Vec<(BrowserKind, Vec<PathBuf>)> {
    #[cfg(target_os = "linux")]
    {
        let home = base_dirs.home_dir();
        let config = base_dirs.config_dir();
        vec![
            (
                BrowserKind::Chrome,
                vec![
                    config.join("google-chrome"),
                    home.join(".var/app/com.google.Chrome/config/google-chrome"),
                ],
            ),
            (
                BrowserKind::Chromium,
                vec![
                    config.join("chromium"),
                    home.join("snap/chromium/common/chromium"),
                    home.join(".var/app/org.chromium.Chromium/config/chromium"),
                ],
            ),
            (
                BrowserKind::Brave,
                vec![
                    config.join("BraveSoftware/Brave-Browser"),
                    home.join(".var/app/com.brave.Browser/config/BraveSoftware/Brave-Browser"),
                    home.join("snap/brave/current/.config/BraveSoftware/Brave-Browser"),
                ],
            ),
            (
                BrowserKind::Edge,
                vec![
                    config.join("microsoft-edge"),
                    home.join(".var/app/com.microsoft.Edge/config/microsoft-edge"),
                ],
            ),
            (
                BrowserKind::Vivaldi,
                vec![
                    config.join("vivaldi"),
                    home.join(".var/app/com.vivaldi.Vivaldi/config/vivaldi"),
                ],
            ),
            (
                BrowserKind::Opera,
                vec![
                    config.join("opera"),
                    home.join(".var/app/com.opera.Opera/config/opera"),
                    home.join("snap/opera/current/.config/opera"),
                ],
            ),
        ]
    }

    #[cfg(target_os = "macos")]
    {
        let app_support = base_dirs.data_dir();
        vec![
            (BrowserKind::Chrome, vec![app_support.join("Google/Chrome")]),
            (BrowserKind::Chromium, vec![app_support.join("Chromium")]),
            (
                BrowserKind::Brave,
                vec![app_support.join("BraveSoftware/Brave-Browser")],
            ),
            (BrowserKind::Edge, vec![app_support.join("Microsoft Edge")]),
            (BrowserKind::Vivaldi, vec![app_support.join("Vivaldi")]),
            (
                BrowserKind::Opera,
                vec![app_support.join("com.operasoftware.Opera")],
            ),
        ]
    }

    #[cfg(target_os = "windows")]
    {
        let local = base_dirs.data_local_dir();
        let roaming = base_dirs.data_dir();
        vec![
            (
                BrowserKind::Chrome,
                vec![local.join("Google").join("Chrome").join("User Data")],
            ),
            (
                BrowserKind::Chromium,
                vec![local.join("Chromium").join("User Data")],
            ),
            (
                BrowserKind::Brave,
                vec![
                    local
                        .join("BraveSoftware")
                        .join("Brave-Browser")
                        .join("User Data"),
                ],
            ),
            (
                BrowserKind::Edge,
                vec![local.join("Microsoft").join("Edge").join("User Data")],
            ),
            (
                BrowserKind::Vivaldi,
                vec![local.join("Vivaldi").join("User Data")],
            ),
            (
                BrowserKind::Opera,
                vec![roaming.join("Opera Software").join("Opera Stable")],
            ),
        ]
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        let _ = base_dirs;
        Vec::new()
    }
}

/// RAII temporary directory that cleans up copied cookie files on drop.
struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(prefix: &str) -> Result<Self, AuthError> {
        let base = std::env::temp_dir();
        let pid = std::process::id();

        for _ in 0..32 {
            let seq = TEMP_DIR_COUNTER.fetch_add(1, Ordering::Relaxed);
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let candidate = base.join(format!("{prefix}-{pid}-{nanos}-{seq}"));
            match fs::create_dir(&candidate) {
                Ok(()) => {
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt;
                        let _ = fs::set_permissions(&candidate, fs::Permissions::from_mode(0o700));
                    }
                    return Ok(Self { path: candidate });
                }
                Err(err) if err.kind() == ErrorKind::AlreadyExists => continue,
                Err(err) => return Err(AuthError::Io(err)),
            }
        }

        Err(AuthError::Io(std::io::Error::new(
            ErrorKind::AlreadyExists,
            "failed to allocate unique temporary directory",
        )))
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn create_mock_gecko_db(path: &Path, wal_mode: bool) -> Connection {
        let conn = Connection::open(path).expect("create temp sqlite db");
        if wal_mode {
            let mode: String = conn
                .query_row("PRAGMA journal_mode=WAL;", [], |row| row.get(0))
                .expect("enable WAL mode");
            assert_eq!(mode.to_ascii_lowercase(), "wal");
        }
        conn.execute(
            "CREATE TABLE moz_cookies (
                id INTEGER PRIMARY KEY,
                host TEXT NOT NULL,
                name TEXT NOT NULL,
                value TEXT NOT NULL
            )",
            [],
        )
        .expect("create moz_cookies table");
        conn
    }

    #[test]
    fn import_from_gecko_sqlite_reads_and_prioritizes_cookies() {
        let dir = TempDirGuard::new("ytmusic-auth-test-gecko").expect("temp dir");
        let db_path = dir.path().join("cookies.sqlite");
        let conn = create_mock_gecko_db(&db_path, false);

        conn.execute_batch(
            "
            INSERT INTO moz_cookies (host, name, value) VALUES
                ('.example.com', 'SAPISID', 'unrelated_domain'),
                ('.google.com', 'SAPISID', 'google_sapisid'),
                ('.youtube.com', 'SAPISID', 'yt_sapisid/123'),
                ('.youtube.com', 'SID', 'yt_sid_val'),
                ('music.youtube.com', 'YSC', 'music_ysc_val');
            ",
        )
        .expect("insert mock cookies");
        drop(conn);

        let imported = import_from_gecko_sqlite(&db_path).expect("import gecko sqlite");
        assert_eq!(imported.sapisid, "yt_sapisid/123");
        assert!(imported.raw_header.contains("SAPISID=yt_sapisid/123"));
        assert!(imported.raw_header.contains("SID=yt_sid_val"));
        assert!(imported.raw_header.contains("YSC=music_ysc_val"));
        assert!(!imported.raw_header.contains("unrelated_domain"));
    }

    #[test]
    fn import_from_gecko_sqlite_handles_locked_wal_browser_db() {
        let dir = TempDirGuard::new("ytmusic-auth-test-wal").expect("temp dir");
        let db_path = dir.path().join("cookies.sqlite");
        let conn = create_mock_gecko_db(&db_path, true);

        conn.execute(
            "INSERT INTO moz_cookies (host, name, value) VALUES ('.youtube.com', 'SAPISID', 'wal_sapisid/999')",
            [],
        )
        .expect("insert initial row");

        // Hold an open write transaction to simulate a running Firefox process locking the DB.
        conn.execute_batch("BEGIN IMMEDIATE; INSERT INTO moz_cookies (host, name, value) VALUES ('.youtube.com', 'TEMP', 'uncommitted');")
            .expect("begin write lock");

        let imported =
            import_from_gecko_sqlite(&db_path).expect("locked WAL DB should still import cleanly");
        assert_eq!(imported.sapisid, "wal_sapisid/999");

        conn.execute_batch("ROLLBACK;").expect("rollback");
    }

    #[tokio::test]
    async fn import_from_browser_uses_gecko_direct_path() {
        let dir = TempDirGuard::new("ytmusic-auth-test-profile").expect("temp dir");
        let db_path = dir.path().join("cookies.sqlite");
        let conn = create_mock_gecko_db(&db_path, false);
        conn.execute(
            "INSERT INTO moz_cookies (host, name, value) VALUES ('.youtube.com', '__Secure-3PAPISID', '3p_token/42')",
            [],
        )
        .expect("insert cookie");
        drop(conn);

        let browser = DetectedBrowser {
            kind: BrowserKind::Firefox,
            label: "Firefox (test)".into(),
            profile_name: Some("test".into()),
            profile_path: Some(dir.path().to_path_buf()),
            uses_ytdlp: false,
        };

        let imported = import_from_browser(&browser, None)
            .await
            .expect("direct gecko import should succeed without yt-dlp");
        assert_eq!(imported.sapisid, "3p_token/42");
    }

    #[test]
    fn discover_gecko_and_chromium_profiles_from_directory_layout() {
        let dir = TempDirGuard::new("ytmusic-auth-test-discovery").expect("temp dir");
        let gecko_root = dir.path().join("firefox");
        let gecko_profile = gecko_root.join("abcd1234.default-release");
        fs::create_dir_all(&gecko_profile).expect("mkdir gecko profile");
        fs::write(gecko_profile.join("cookies.sqlite"), b"").expect("write dummy sqlite");
        fs::write(
            gecko_root.join("profiles.ini"),
            "[Profile0]\nName=default-release\nIsRelative=1\nPath=abcd1234.default-release\nDefault=1\n",
        )
        .expect("write profiles.ini");

        let mut seen = HashSet::new();
        let mut found = Vec::new();
        discover_gecko_profiles(BrowserKind::Firefox, &gecko_root, &mut seen, &mut found);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].kind, BrowserKind::Firefox);
        assert_eq!(found[0].label, "Firefox (default-release)");
        assert!(!found[0].uses_ytdlp);

        let chrome_root = dir.path().join("chrome");
        let default_prof = chrome_root.join("Default");
        let work_prof = chrome_root.join("Profile 1");
        fs::create_dir_all(default_prof.join("Network")).expect("mkdir Default/Network");
        fs::create_dir_all(&work_prof).expect("mkdir Profile 1");
        fs::write(default_prof.join("Network").join("Cookies"), b"").expect("write default cookie");
        fs::write(work_prof.join("Cookies"), b"").expect("write work cookie");
        fs::write(
            chrome_root.join("Local State"),
            r#"{"profile":{"info_cache":{"Default":{"name":"Personal"},"Profile 1":{"name":"Work"}}}}"#,
        )
        .expect("write Local State");

        let mut chrome_found = Vec::new();
        discover_chromium_profiles(
            BrowserKind::Chrome,
            &chrome_root,
            &mut seen,
            &mut chrome_found,
        );
        assert_eq!(chrome_found.len(), 2);
        assert_eq!(chrome_found[0].label, "Google Chrome (Personal)");
        assert_eq!(chrome_found[0].profile_name.as_deref(), Some("Default"));
        assert!(chrome_found[0].uses_ytdlp);
        assert_eq!(chrome_found[1].label, "Google Chrome (Work)");
        assert_eq!(chrome_found[1].profile_name.as_deref(), Some("Profile 1"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn import_from_browser_chromium_parses_ytdlp_output_and_cleans_temp_file() {
        use std::os::unix::fs::PermissionsExt;

        let dir = TempDirGuard::new("ytmusic-auth-test-ytdlp").expect("temp dir");
        let fake_ytdlp = dir.path().join("fake-yt-dlp");
        let record_path = dir.path().join("recorded-cookies-path.txt");

        let script = format!(
            "#!/bin/sh\n\
             COOKIES_OUT=\"\"\n\
             while [ \"$#\" -gt 0 ]; do\n\
               if [ \"$1\" = \"--cookies\" ]; then\n\
                 COOKIES_OUT=\"$2\"\n\
                 shift 2\n\
               else\n\
                 shift\n\
               fi\n\
             done\n\
             printf '%s' \"$COOKIES_OUT\" > \"{}\"\n\
             printf '# Netscape HTTP Cookie File\\n.youtube.com\\tTRUE\\t/\\tTRUE\\t1900000000\\tSAPISID\\tchromium_sapisid/77\\n#HttpOnly_.youtube.com\\tTRUE\\t/\\tTRUE\\t1900000000\\tSID\\tchromium_sid\\n' > \"$COOKIES_OUT\"\n",
            record_path.display()
        );
        fs::write(&fake_ytdlp, script).expect("write fake yt-dlp");
        fs::set_permissions(&fake_ytdlp, fs::Permissions::from_mode(0o755))
            .expect("chmod fake yt-dlp");

        let browser = DetectedBrowser {
            kind: BrowserKind::Chrome,
            label: "Google Chrome (Default)".into(),
            profile_name: Some("Default".into()),
            profile_path: None,
            uses_ytdlp: true,
        };

        let imported = import_from_browser(&browser, Some(&fake_ytdlp))
            .await
            .expect("chromium yt-dlp import should succeed");
        assert_eq!(imported.sapisid, "chromium_sapisid/77");
        assert!(imported.raw_header.contains("SID=chromium_sid"));

        let temp_cookie_path =
            PathBuf::from(fs::read_to_string(&record_path).expect("read recorded path"));
        assert!(
            !temp_cookie_path.exists(),
            "temporary cookie file must be deleted immediately after import"
        );
    }
}
