//! Cross-platform launch-on-boot integration for Linux, macOS, and Windows.
//!
//! - **Linux / Unix desktop**: manages `$XDG_CONFIG_HOME/autostart/ytmusic.desktop`
//!   (falling back to `~/.config/autostart/ytmusic.desktop`).
//! - **macOS**: manages `~/Library/LaunchAgents/io.ryanbarlow97.ytmusic.plist`.
//! - **Windows**: manages `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\YTMusic`
//!   using `reg.exe`.

#[cfg(unix)]
use std::ffi::OsStr;
#[cfg(unix)]
use std::fs;
#[cfg(unix)]
use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::sync::atomic::{AtomicU64, Ordering};

#[cfg(all(not(unix), test))]
use std::ffi::OsStr;
#[cfg(all(not(unix), test))]
use std::path::PathBuf;

/// Application display name used in desktop entries and registry keys.
const APP_NAME: &str = "YTMusic";

/// Reverse-DNS identifier used for the macOS LaunchAgent label and filename.
const LAUNCH_AGENT_LABEL: &str = "io.ryanbarlow97.ytmusic";

/// Desktop entry filename placed inside the XDG autostart directory.
#[cfg(all(unix, any(not(target_os = "macos"), test)))]
const LINUX_DESKTOP_FILENAME: &str = "ytmusic.desktop";

/// LaunchAgent plist filename placed inside `~/Library/LaunchAgents`.
#[cfg(any(target_os = "macos", test))]
const MACOS_PLIST_FILENAME: &str = "io.ryanbarlow97.ytmusic.plist";

/// Windows registry key for per-user startup applications.
#[cfg(target_os = "windows")]
const WINDOWS_RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";

/// Enables or disables launching YTMusic automatically when the user logs in, without a window if it is to
/// stay in the tray, which macOS does not have.
pub fn set_autostart(enabled: bool, in_tray: bool) -> Result<(), String> {
    platform::set_autostart(enabled, in_tray)
}

/// Returns `true` if YTMusic is currently configured to launch on user login.
pub fn is_autostart_enabled() -> bool {
    platform::is_autostart_enabled()
}

/// Formats a Freedesktop `.desktop` autostart entry pointing to `exec_path`.
///
/// The executable path is always double-quoted and escaped per the Freedesktop
/// Desktop Entry Specification so paths containing spaces, quotes, dollar signs,
/// backticks, backslashes, or percent signs launch reliably.
pub fn format_linux_desktop_entry(exec_path: &str, in_tray: bool) -> String {
    let escaped_exec = escape_desktop_exec_arg(exec_path);
    let option = if in_tray { " --start-hidden" } else { "" };
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Version=1.0\n\
         Name={APP_NAME}\n\
         Comment=Native YouTube Music desktop player\n\
         Exec=\"{escaped_exec}\"{option}\n\
         Icon=ytmusic\n\
         Terminal=false\n\
         StartupNotify=false\n\
         Categories=AudioVideo;Audio;Music;Player;\n\
         X-GNOME-Autostart-enabled=true\n"
    )
}

/// Formats a macOS `launchd` LaunchAgent XML property list pointing to `exec_path`.
///
/// Sets `RunAtLoad` to `true` and `KeepAlive` to `false` so the app launches once
/// at login without being respawned after the user quits it.
pub fn format_macos_launch_agent(exec_path: &str) -> String {
    let escaped_exec = escape_xml(exec_path);
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \
         \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n\
         <dict>\n\
         \t<key>Label</key>\n\
         \t<string>{LAUNCH_AGENT_LABEL}</string>\n\
         \t<key>ProgramArguments</key>\n\
         \t<array>\n\
         \t\t<string>{escaped_exec}</string>\n\
         \t</array>\n\
         \t<key>RunAtLoad</key>\n\
         \t<true/>\n\
         \t<key>KeepAlive</key>\n\
         \t<false/>\n\
         </dict>\n\
         </plist>\n"
    )
}

/// Escapes an argument for inclusion inside double quotes of a `.desktop` `Exec=` value.
///
/// Per the Freedesktop Desktop Entry Specification:
/// - Desktop string unescaping runs before `Exec` argument unquoting, so `"`, `` ` ``,
///   `$`, and `\` inside quotes require double-escaped backslashes (`\\"`, `` \\` ``,
///   `\\$`, `\\\\`).
/// - Literal `%` is escaped as `%%` to avoid field-code expansion.
/// - CR/LF and NUL control characters are stripped to prevent desktop-entry key injection.
fn escape_desktop_exec_arg(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for ch in path.chars() {
        match ch {
            '\0' | '\r' | '\n' => {}
            '\\' => out.push_str("\\\\\\\\"),
            '"' => out.push_str("\\\\\""),
            '$' => out.push_str("\\\\$"),
            '`' => out.push_str("\\\\`"),
            '%' => out.push_str("%%"),
            other => out.push(other),
        }
    }
    out
}

/// Escapes a string for safe inclusion inside an XML element body and strips
/// invalid XML 1.0 control characters.
fn escape_xml(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if c < '\u{20}' && c != '\t' => {}
            other => out.push(other),
        }
    }
    out
}

/// Formats a Windows `Run` registry value with double quotes so paths containing
/// spaces execute cleanly.
#[cfg(any(target_os = "windows", test))]
fn format_windows_run_value(exec_path: &str, in_tray: bool) -> String {
    let sanitized: String = exec_path
        .strip_prefix(r"\\?\")
        .filter(|rest| !rest.starts_with("UNC\\"))
        .unwrap_or(exec_path)
        .chars()
        .filter(|&c| !matches!(c, '\0' | '\r' | '\n' | '"'))
        .collect();
    let option = if in_tray { " --start-hidden" } else { "" };
    format!("\"{sanitized}\"{option}")
}

#[cfg(all(unix, any(not(target_os = "macos"), test)))]
fn resolve_linux_autostart_path_from(
    xdg_config_home: Option<&OsStr>,
    home: Option<&OsStr>,
) -> Option<PathBuf> {
    if let Some(xdg) = xdg_config_home.filter(|v| !v.is_empty()) {
        let dir = PathBuf::from(xdg);
        if dir.is_absolute() {
            return Some(dir.join("autostart").join(LINUX_DESKTOP_FILENAME));
        }
    }
    let home_dir = home.filter(|v| !v.is_empty()).map(PathBuf::from)?;
    Some(
        home_dir
            .join(".config")
            .join("autostart")
            .join(LINUX_DESKTOP_FILENAME),
    )
}

#[cfg(any(all(unix, not(target_os = "macos")), test))]
fn is_desktop_entry_active(contents: &str) -> bool {
    let mut in_desktop_entry = false;
    let mut has_exec = false;

    for raw_line in contents.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            in_desktop_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_desktop_entry {
            continue;
        }
        if let Some((key, value)) = line.split_once('=') {
            let key = key.trim();
            let value = value.trim();
            if key == "Exec" && !value.is_empty() {
                has_exec = true;
            } else if (key == "Hidden" && value.eq_ignore_ascii_case("true"))
                || (key == "X-GNOME-Autostart-enabled" && value.eq_ignore_ascii_case("false"))
            {
                return false;
            }
        }
    }

    has_exec
}

#[cfg(any(target_os = "macos", test))]
fn resolve_macos_launch_agent_path_from(home: Option<&OsStr>) -> Option<PathBuf> {
    let home_dir = home.filter(|v| !v.is_empty()).map(PathBuf::from)?;
    Some(
        home_dir
            .join("Library")
            .join("LaunchAgents")
            .join(MACOS_PLIST_FILENAME),
    )
}

#[cfg(any(unix, target_os = "windows"))]
fn current_executable_path() -> Result<String, String> {
    #[cfg(target_os = "linux")]
    if let Ok(appimage) = std::env::var("APPIMAGE")
        && !appimage.is_empty()
        && Path::new(&appimage).is_absolute()
    {
        return Ok(appimage);
    }

    let exe = std::env::current_exe()
        .map_err(|err| format!("failed to locate current executable: {err}"))?;
    exe.into_os_string()
        .into_string()
        .map_err(|_| "current executable path contains invalid UTF-8".to_string())
}

#[cfg(unix)]
fn write_file_atomic(target: &Path, contents: &str) -> Result<(), String> {
    static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

    let parent = target.parent().ok_or_else(|| {
        format!(
            "autostart path has no parent directory: {}",
            target.display()
        )
    })?;
    fs::create_dir_all(parent)
        .map_err(|err| format!("failed to create directory {}: {err}", parent.display()))?;

    let file_name = target
        .file_name()
        .and_then(OsStr::to_str)
        .unwrap_or("autostart");
    let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp = parent.join(format!(".{file_name}.{}.{seq}.tmp", std::process::id()));

    if let Err(err) = fs::write(&tmp, contents) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("failed to write {}: {err}", tmp.display()));
    }

    if let Err(err) = fs::rename(&tmp, target) {
        let _ = fs::remove_file(&tmp);
        return Err(format!(
            "failed to install autostart file {}: {err}",
            target.display()
        ));
    }

    Ok(())
}

#[cfg(all(unix, not(target_os = "macos")))]
mod platform {
    use super::*;
    use std::io::ErrorKind;

    fn resolve_path() -> Result<PathBuf, String> {
        let xdg = std::env::var_os("XDG_CONFIG_HOME");
        let home = std::env::var_os("HOME").or_else(|| {
            directories::BaseDirs::new().map(|dirs| dirs.home_dir().as_os_str().to_os_string())
        });
        resolve_linux_autostart_path_from(xdg.as_deref(), home.as_deref())
            .ok_or_else(|| "could not determine XDG autostart directory".to_string())
    }

    pub fn set_autostart(enabled: bool, in_tray: bool) -> Result<(), String> {
        let path = resolve_path()?;
        if enabled {
            let exe = current_executable_path()?;
            let entry = format_linux_desktop_entry(&exe, in_tray);
            write_file_atomic(&path, &entry)?;
            tracing::info!(path = %path.display(), "enabled launch on boot");
        } else {
            match fs::remove_file(&path) {
                Ok(()) => tracing::info!(path = %path.display(), "disabled launch on boot"),
                Err(err) if err.kind() == ErrorKind::NotFound => {}
                Err(err) => {
                    return Err(format!(
                        "failed to remove autostart file {}: {err}",
                        path.display()
                    ));
                }
            }
        }
        Ok(())
    }

    pub fn is_autostart_enabled() -> bool {
        let Ok(path) = resolve_path() else {
            return false;
        };
        match fs::read_to_string(&path) {
            Ok(contents) => is_desktop_entry_active(&contents),
            Err(_) => false,
        }
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::*;
    use std::io::ErrorKind;

    fn resolve_path() -> Result<PathBuf, String> {
        let home = std::env::var_os("HOME").or_else(|| {
            directories::BaseDirs::new().map(|dirs| dirs.home_dir().as_os_str().to_os_string())
        });
        resolve_macos_launch_agent_path_from(home.as_deref())
            .ok_or_else(|| "could not determine macOS LaunchAgents directory".to_string())
    }

    pub fn set_autostart(enabled: bool, _in_tray: bool) -> Result<(), String> {
        let path = resolve_path()?;
        if enabled {
            let exe = current_executable_path()?;
            let plist = format_macos_launch_agent(&exe);
            write_file_atomic(&path, &plist)?;
            tracing::info!(path = %path.display(), "enabled launch on boot");
        } else {
            match fs::remove_file(&path) {
                Ok(()) => tracing::info!(path = %path.display(), "disabled launch on boot"),
                Err(err) if err.kind() == ErrorKind::NotFound => {}
                Err(err) => {
                    return Err(format!(
                        "failed to remove LaunchAgent {}: {err}",
                        path.display()
                    ));
                }
            }
        }
        Ok(())
    }

    pub fn is_autostart_enabled() -> bool {
        let Ok(path) = resolve_path() else {
            return false;
        };
        path.is_file()
    }
}

#[cfg(target_os = "windows")]
mod platform {
    use super::*;
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    fn reg_command() -> Command {
        let mut cmd = Command::new("reg.exe");
        cmd.creation_flags(CREATE_NO_WINDOW).stdin(Stdio::null());
        cmd
    }

    pub fn set_autostart(enabled: bool, in_tray: bool) -> Result<(), String> {
        if enabled {
            let exe = current_executable_path()?;
            let value = format_windows_run_value(&exe, in_tray);
            let output = reg_command()
                .args([
                    "add",
                    WINDOWS_RUN_KEY,
                    "/v",
                    APP_NAME,
                    "/t",
                    "REG_SZ",
                    "/d",
                    &value,
                    "/f",
                ])
                .output()
                .map_err(|err| format!("failed to run reg.exe: {err}"))?;

            if !output.status.success() {
                let stderr = String::from_utf8_lossy(&output.stderr);
                return Err(format!(
                    "reg.exe add failed ({}): {}",
                    output.status,
                    stderr.trim()
                ));
            }
            tracing::info!("enabled Windows launch on boot");
        } else {
            if !is_autostart_enabled() {
                return Ok(());
            }
            let output = reg_command()
                .args(["delete", WINDOWS_RUN_KEY, "/v", APP_NAME, "/f"])
                .output()
                .map_err(|err| format!("failed to run reg.exe: {err}"))?;

            if !output.status.success() && is_autostart_enabled() {
                let stderr = String::from_utf8_lossy(&output.stderr);
                return Err(format!(
                    "reg.exe delete failed ({}): {}",
                    output.status,
                    stderr.trim()
                ));
            }
            tracing::info!("disabled Windows launch on boot");
        }
        Ok(())
    }

    pub fn is_autostart_enabled() -> bool {
        reg_command()
            .args(["query", WINDOWS_RUN_KEY, "/v", APP_NAME])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    }
}

#[cfg(not(any(unix, target_os = "windows")))]
mod platform {
    pub fn set_autostart(_enabled: bool, _in_tray: bool) -> Result<(), String> {
        Err("launch on boot is not supported on this platform".to_string())
    }

    pub fn is_autostart_enabled() -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linux_desktop_entry_quotes_simple_and_spaced_paths() {
        let simple = format_linux_desktop_entry("/usr/bin/ytmusic", false);
        assert!(simple.starts_with("[Desktop Entry]\n"));
        assert!(simple.contains("Type=Application\n"));
        assert!(simple.contains("Name=YTMusic\n"));
        assert!(simple.contains("Exec=\"/usr/bin/ytmusic\"\n"));
        assert!(simple.contains("X-GNOME-Autostart-enabled=true\n"));
        assert!(is_desktop_entry_active(&simple));

        let spaced = format_linux_desktop_entry("/opt/My Apps/YT Music/ytmusic", true);
        assert!(spaced.contains("Exec=\"/opt/My Apps/YT Music/ytmusic\" --start-hidden\n"));
        assert!(is_desktop_entry_active(&spaced));
    }

    #[test]
    fn linux_desktop_entry_escapes_special_characters_and_prevents_injection() {
        let path = "/home/user/bin/a\"b$c`d\\e%f\nHidden=true\r\nX-Injected=1";
        let entry = format_linux_desktop_entry(path, false);
        assert!(entry.contains(
            "Exec=\"/home/user/bin/a\\\\\"b\\\\$c\\\\`d\\\\\\\\e%%fHidden=trueX-Injected=1\"\n"
        ));
        assert!(!entry.contains("\nHidden=true"));
        assert!(!entry.contains("\nX-Injected=1"));
        assert!(is_desktop_entry_active(&entry));
    }

    #[test]
    fn linux_desktop_entry_active_respects_disabled_flags() {
        let enabled = format_linux_desktop_entry("/usr/bin/ytmusic", false);
        assert!(is_desktop_entry_active(&enabled));

        let hidden = format!("{enabled}Hidden=true\n");
        assert!(!is_desktop_entry_active(&hidden));

        let gnome_disabled = enabled.replace(
            "X-GNOME-Autostart-enabled=true",
            "X-GNOME-Autostart-enabled=false",
        );
        assert!(!is_desktop_entry_active(&gnome_disabled));
    }

    #[cfg(unix)]
    #[test]
    fn linux_autostart_path_prefers_xdg_config_home_and_falls_back_to_home() {
        let xdg_path = resolve_linux_autostart_path_from(
            Some(OsStr::new("/tmp/custom-config")),
            Some(OsStr::new("/home/alice")),
        );
        assert_eq!(
            xdg_path,
            Some(PathBuf::from(
                "/tmp/custom-config/autostart/ytmusic.desktop"
            ))
        );

        let fallback = resolve_linux_autostart_path_from(None, Some(OsStr::new("/home/alice")));
        assert_eq!(
            fallback,
            Some(PathBuf::from(
                "/home/alice/.config/autostart/ytmusic.desktop"
            ))
        );

        let relative_xdg = resolve_linux_autostart_path_from(
            Some(OsStr::new("relative/config")),
            Some(OsStr::new("/home/alice")),
        );
        assert_eq!(
            relative_xdg,
            Some(PathBuf::from(
                "/home/alice/.config/autostart/ytmusic.desktop"
            ))
        );
    }

    #[test]
    fn macos_launch_agent_formats_valid_plist_and_escapes_xml() {
        let plist = format_macos_launch_agent(
            "/Applications/My & <Apps>/\"YTMusic's\".app/Contents/MacOS/ytmusic\n\0",
        );
        assert!(plist.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n"));
        assert!(plist.contains("<key>Label</key>\n\t<string>io.ryanbarlow97.ytmusic</string>\n"));
        assert!(plist.contains(
            "<string>/Applications/My &amp; &lt;Apps&gt;/&quot;YTMusic&apos;s&quot;.app/Contents/MacOS/ytmusic</string>"
        ));
        assert!(plist.contains("<key>RunAtLoad</key>\n\t<true/>\n"));
        assert!(plist.contains("<key>KeepAlive</key>\n\t<false/>\n"));
    }

    #[test]
    fn macos_launch_agent_path_resolution() {
        let path = resolve_macos_launch_agent_path_from(Some(OsStr::new("/Users/alice")));
        assert_eq!(
            path,
            Some(PathBuf::from(
                "/Users/alice/Library/LaunchAgents/io.ryanbarlow97.ytmusic.plist"
            ))
        );
        assert_eq!(resolve_macos_launch_agent_path_from(None), None);
    }

    #[test]
    fn windows_run_value_quotes_and_strips_verbatim_prefix() {
        assert_eq!(
            format_windows_run_value(r"C:\Program Files\YTMusic\ytmusic.exe", false),
            r#""C:\Program Files\YTMusic\ytmusic.exe""#
        );
        assert_eq!(
            format_windows_run_value(r"\\?\C:\Program Files\YTMusic\ytmusic.exe", true),
            r#""C:\Program Files\YTMusic\ytmusic.exe" --start-hidden"#
        );
        assert_eq!(
            format_windows_run_value("C:\\Apps\\yt\"music\r\n.exe", false),
            r#""C:\Apps\ytmusic.exe""#
        );
    }
}
