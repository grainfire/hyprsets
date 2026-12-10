use crate::config::write_atomic;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct AppState {
    pub last_tab_id: Option<String>,
}

pub fn default_state_path() -> PathBuf {
    let home = std::env::var("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("."));
    home.join(".config").join("hyprsets").join("state.toml")
}

impl AppState {
    pub fn load(path: &Path) -> Self {
        match fs::read_to_string(path) {
            Ok(raw) => toml::from_str(&raw).unwrap_or_else(|err| {
                eprintln!(
                    "warning: failed to parse state file {}: {}",
                    path.display(),
                    err
                );
                Self::default()
            }),
            Err(err) if err.kind() == ErrorKind::NotFound => Self::default(),
            Err(err) => {
                eprintln!(
                    "warning: failed to read state file {}: {}",
                    path.display(),
                    err
                );
                Self::default()
            }
        }
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("failed to create state dir: {}", parent.display()))?;
        }
        let serialized = toml::to_string_pretty(self).context("failed to serialize state")?;
        write_atomic(path, &serialized)
            .with_context(|| format!("failed to write state file: {}", path.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_state_save_is_atomic_and_cleans_up_temp_files() {
        let dir = std::env::temp_dir().join(format!("hyprsets-state-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("state.toml");

        let state = AppState {
            last_tab_id: Some("work".into()),
        };
        state.save(&path).expect("state save should succeed");
        let loaded = AppState::load(&path);
        assert_eq!(loaded.last_tab_id.as_deref(), Some("work"));

        let entries: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(entries, vec!["state.toml"]);

        let _ = fs::remove_dir_all(&dir);
    }
}
