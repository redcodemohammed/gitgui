//! What the app remembers between runs. Never the Gitea token.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

const RECENT: usize = 10;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Repositories, the last opened first.
    pub recent: Vec<PathBuf>,
    /// Address of the Gitea server.
    pub gitea: Option<String>,
}

pub fn default_file() -> PathBuf {
    let config = dirs::config_dir().unwrap_or_default();
    config.join("gitgui").join("settings.json")
}

impl Settings {
    /// Falls back to defaults, and sets a broken file aside.
    pub fn load(file: &Path) -> Settings {
        let Ok(text) = fs::read(file) else {
            return Settings::default();
        };
        serde_json::from_slice(&text).unwrap_or_else(|_| {
            let _ = fs::rename(file, file.with_added_extension("broken"));
            Settings::default()
        })
    }

    pub fn save(&self, file: &Path) -> io::Result<()> {
        let folder = file.parent().unwrap_or(Path::new("."));
        fs::create_dir_all(folder)?;
        let mut new = tempfile::NamedTempFile::new_in(folder)?;
        new.write_all(&serde_json::to_vec_pretty(self)?)?;
        new.persist(file)?;
        Ok(())
    }

    /// Moves a repository to the front of the recent ones.
    pub fn opened(&mut self, repo: &Path) {
        // JSON can't hold other names, and saving would fail.
        if repo.to_str().is_none() {
            return;
        }
        self.recent.retain(|path| path != repo);
        self.recent.insert(0, repo.to_path_buf());
        self.recent.truncate(RECENT);
    }
}
