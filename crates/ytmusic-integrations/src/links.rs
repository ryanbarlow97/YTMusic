//! Opens `ytmd://` links in this app. YTMDesktop made them up, and apps and web pages have them.

/// Makes this app the one for such links, as YTMDesktop does at every start. Takes a moment.
pub fn claim() {
    if let Err(why) = platform::claim() {
        tracing::debug!("links open elsewhere: {why}");
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use std::path::PathBuf;
    use std::process::Command;

    const APP: &str = "ytmusic.desktop";
    const KIND: &str = "x-scheme-handler/ytmd";

    pub fn claim() -> Result<(), String> {
        if !is_installed() {
            return Err(format!("{APP} is not installed"));
        }
        let ask = |words: &[&str]| {
            let answer = Command::new("xdg-mime").args(words).output();
            answer.map_err(|why| why.to_string())
        };
        let now = ask(&["query", "default", KIND])?.stdout;
        if String::from_utf8_lossy(&now).trim() != APP {
            ask(&["default", APP, KIND])?;
        }
        Ok(())
    }

    /// Without an entry of the app, nothing would open links at all.
    fn is_installed() -> bool {
        let var = |name: &str| std::env::var_os(name).filter(|folders| !folders.is_empty());
        let own = var("XDG_DATA_HOME").map(PathBuf::from);
        let own = own.or_else(|| Some(PathBuf::from(var("HOME")?).join(".local/share")));
        let all = var("XDG_DATA_DIRS").unwrap_or_else(|| "/usr/local/share:/usr/share".into());
        own.into_iter()
            .chain(std::env::split_paths(&all))
            .any(|folder| folder.join("applications").join(APP).is_file())
    }
}

#[cfg(windows)]
mod platform {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Output};

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    pub fn claim() -> Result<(), String> {
        let app = std::env::current_exe().map_err(|why| why.to_string())?;
        let opens = format!("\"{}\" \"%1\"", app.display());
        for scheme in ["ytmd", "ytmusic"] {
            let place = format!(r"HKCU\Software\Classes\{scheme}");
            let command = format!(r"{place}\shell\open\command");
            let now = registry(&["query", &command, "/ve"])?.stdout;
            if String::from_utf8_lossy(&now).contains(&opens) {
                continue;
            }
            registry(&["add", &place, "/ve", "/d", "URL:YTMusic", "/f"])?;
            registry(&["add", &place, "/v", "URL Protocol", "/d", "", "/f"])?;
            registry(&["add", &command, "/ve", "/d", &opens, "/f"])?;
        }
        Ok(())
    }

    fn registry(words: &[&str]) -> Result<Output, String> {
        let mut registry = Command::new("reg.exe");
        let registry = registry.creation_flags(CREATE_NO_WINDOW).args(words);
        registry.output().map_err(|why| why.to_string())
    }
}

/// On macOS only apps in a bundle can have links.
#[cfg(not(any(target_os = "linux", windows)))]
mod platform {
    pub fn claim() -> Result<(), String> {
        Err("this system takes none from a bare program".to_owned())
    }
}
