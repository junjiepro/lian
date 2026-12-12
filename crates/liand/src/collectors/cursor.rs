use super::passive::{self, PassiveCollector};
use crate::state::AppState;
use serde_json::Value;
use std::path::PathBuf;

pub(crate) fn data_dirs() -> Vec<PathBuf> {
    if let Some(dir) = std::env::var_os("CURSOR_DATA_DIR").filter(|p| !p.is_empty()) {
        return vec![dir.into()];
    }
    #[cfg(target_os = "windows")]
    {
        std::env::var_os("APPDATA")
            .map(|p| vec![PathBuf::from(p).join("Cursor/User")])
            .unwrap_or_default()
    }
    #[cfg(target_os = "macos")]
    {
        passive::home_dir()
            .map(|p| vec![p.join("Library/Application Support/Cursor/User")])
            .unwrap_or_default()
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let config = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|p| !p.is_empty())
            .map(PathBuf::from)
            .or_else(|| passive::home_dir().map(|p| p.join(".config")));
        config
            .map(|p| vec![p.join("Cursor/User")])
            .unwrap_or_default()
    }
}

pub(super) fn collector() -> PassiveCollector {
    PassiveCollector::new("cursor", data_dirs())
}

pub fn ingest_hook(state: &AppState, body: Value) {
    passive::ingest_hook(state, "cursor", body);
}
