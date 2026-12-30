use crate::error::{CoreError, CoreResult};
use crate::types::AppConfig;
use directories::ProjectDirs;
use std::fs;
use std::path::PathBuf;

pub const APP_ID: &str = "YTMusic";
pub const KEYRING_SERVICE: &str = "io.ryanbarlow97.ytmusic";

#[derive(Debug, Clone)]
pub struct AppPaths {
    pub config_dir: PathBuf,
    pub data_dir: PathBuf,
    pub cache_dir: PathBuf,
}

impl AppPaths {
    pub fn resolve() -> CoreResult<Self> {
        // Allow isolated throwaway sessions (e.g. testing) via YTMUSIC_DATA_DIR without touching user data
        if let Ok(override_dir) = std::env::var("YTMUSIC_DATA_DIR") {
            let root = PathBuf::from(override_dir);
            let paths = Self {
                config_dir: root.join("config"),
                data_dir: root.join("data"),
                cache_dir: root.join("cache"),
            };
            paths.ensure_dirs()?;
            return Ok(paths);
        }

        let dirs = ProjectDirs::from("io", "ryanbarlow97", APP_ID).ok_or_else(|| {
            CoreError::Config("could not resolve OS application directories".into())
        })?;
        let paths = Self {
            config_dir: dirs.config_dir().to_path_buf(),
            data_dir: dirs.data_local_dir().to_path_buf(),
            cache_dir: dirs.cache_dir().to_path_buf(),
        };
        paths.ensure_dirs()?;
        Ok(paths)
    }

    pub fn ensure_dirs(&self) -> CoreResult<()> {
        fs::create_dir_all(&self.config_dir)?;
        fs::create_dir_all(&self.data_dir)?;
        fs::create_dir_all(&self.cache_dir)?;
        Ok(())
    }

    pub fn config_file(&self) -> PathBuf {
        self.config_dir.join("config.toml")
    }

    pub fn db_file(&self) -> PathBuf {
        self.data_dir.join("ytmusic.sqlite")
    }

    pub fn default_downloads_dir(&self) -> PathBuf {
        self.data_dir.join("downloads")
    }

    pub fn bin_dir(&self) -> PathBuf {
        self.data_dir.join("bin")
    }

    pub fn covers_cache_dir(&self) -> PathBuf {
        self.cache_dir.join("covers")
    }
}

pub fn load_config(paths: &AppPaths) -> AppConfig {
    let file = paths.config_file();
    match fs::read_to_string(&file) {
        Ok(raw) => toml::from_str(&raw).unwrap_or_else(|err| {
            tracing::warn!("invalid config.toml ({err}), using defaults");
            AppConfig::default()
        }),
        Err(_) => AppConfig::default(),
    }
}

pub fn save_config(paths: &AppPaths, config: &AppConfig) -> CoreResult<()> {
    paths.ensure_dirs()?;
    let target = paths.config_file();
    let encoded = toml::to_string_pretty(config)
        .map_err(|e| CoreError::Config(format!("failed to serialize config: {e}")))?;
    let tmp = target.with_extension(format!("toml.{}.tmp", uuid::Uuid::new_v4()));
    fs::write(&tmp, encoded)?;
    fs::rename(&tmp, &target)?;
    Ok(())
}

/// Cross-platform OS keyring wrapper (Secret Service via zbus on Linux, Credential Manager on Windows, Keychain on macOS).
pub struct SecretStore;

impl SecretStore {
    pub fn get(key: &str) -> Option<String> {
        if std::env::var("YTMUSIC_NO_KEYRING").is_ok() {
            return None;
        }
        let entry = keyring::Entry::new(KEYRING_SERVICE, key).ok()?;
        entry.get_password().ok()
    }

    pub fn set(key: &str, value: &str) -> CoreResult<()> {
        if std::env::var("YTMUSIC_NO_KEYRING").is_ok() {
            return Ok(());
        }
        let entry = keyring::Entry::new(KEYRING_SERVICE, key)
            .map_err(|e| CoreError::Config(format!("keyring init failed: {e}")))?;
        entry
            .set_password(value)
            .map_err(|e| CoreError::Config(format!("keyring save failed: {e}")))
    }

    pub fn delete(key: &str) -> CoreResult<()> {
        if std::env::var("YTMUSIC_NO_KEYRING").is_ok() {
            return Ok(());
        }
        let entry = keyring::Entry::new(KEYRING_SERVICE, key)
            .map_err(|e| CoreError::Config(format!("keyring init failed: {e}")))?;
        let _ = entry.delete_credential();
        Ok(())
    }
}
