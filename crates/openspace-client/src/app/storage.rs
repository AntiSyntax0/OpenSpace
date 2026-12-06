//! Config/data directories (with portable mode) and persisted settings.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct Dirs {
    pub config: PathBuf,
    pub data: PathBuf,
    pub portable: bool,
}

/// If `portable` or `portable.txt` sits in `exe_dir`, everything lives in `<exe_dir>/data`.
pub fn portable_root(exe_dir: &Path) -> Option<PathBuf> {
    ["portable", "portable.txt"]
        .iter()
        .any(|n| exe_dir.join(n).exists())
        .then(|| exe_dir.join("data"))
}

impl Dirs {
    pub fn resolve() -> Dirs {
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf));
        if let Some(root) = exe_dir.as_deref().and_then(portable_root) {
            return Dirs {
                config: root.clone(),
                data: root,
                portable: true,
            };
        }
        match directories::ProjectDirs::from("org", "OpenSpace", "OpenSpace") {
            Some(pd) => Dirs {
                config: pd.config_dir().to_path_buf(),
                data: pd.data_dir().to_path_buf(),
                portable: false,
            },
            None => {
                let root = PathBuf::from("openspace-data-local");
                Dirs {
                    config: root.clone(),
                    data: root,
                    portable: false,
                }
            }
        }
    }
    /// Everything under one explicit directory (`--data-dir`, tests).
    pub fn with_root(root: &Path) -> Dirs {
        Dirs {
            config: root.to_path_buf(),
            data: root.to_path_buf(),
            portable: true,
        }
    }
    pub fn settings_path(&self) -> PathBuf {
        self.config.join("settings.json")
    }
    pub fn solo_dir(&self) -> PathBuf {
        self.data.join("solo")
    }
    /// Places to look for sprite overrides (`assets/sprites/<key>.png`).
    pub fn sprite_dirs(&self) -> Vec<PathBuf> {
        let mut v = vec![self.data.join("sprites")];
        if let Ok(exe) = std::env::current_exe() {
            if let Some(d) = exe.parent() {
                v.push(d.join("assets/sprites"));
                // target/<profile>/ -> repo root
                if let Some(root) = d.parent().and_then(Path::parent) {
                    v.push(root.join("assets/sprites"));
                }
            }
        }
        v.push(PathBuf::from("assets/sprites"));
        v
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SavedSession {
    pub server: String,
    pub username: String,
    pub token: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub ui_scale: f32,
    pub fullscreen: bool,
    pub volume: f32,
    pub edge_pan: bool,
    pub last_server: String,
    pub recent_servers: Vec<String>,
    pub sessions: Vec<SavedSession>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            ui_scale: 1.0,
            fullscreen: false,
            volume: 0.8,
            edge_pan: true,
            last_server: format!("127.0.0.1:{}", openspace_proto::DEFAULT_PORT),
            recent_servers: Vec::new(),
            sessions: Vec::new(),
        }
    }
}

impl Settings {
    pub fn load(dirs: &Dirs) -> Settings {
        std::fs::read_to_string(dirs.settings_path())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, dirs: &Dirs) {
        let path = dirs.settings_path();
        if let Some(p) = path.parent() {
            let _ = std::fs::create_dir_all(p);
        }
        if let Ok(s) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(path, s);
        }
    }

    pub fn remember_server(&mut self, addr: &str) {
        self.last_server = addr.to_string();
        self.recent_servers.retain(|s| s != addr);
        self.recent_servers.insert(0, addr.to_string());
        self.recent_servers.truncate(8);
    }

    pub fn session_for(&self, server: &str) -> Option<&SavedSession> {
        self.sessions.iter().find(|s| s.server == server)
    }

    pub fn set_session(&mut self, server: &str, username: &str, token: &str) {
        self.sessions.retain(|s| s.server != server);
        self.sessions.push(SavedSession {
            server: server.into(),
            username: username.into(),
            token: token.into(),
        });
    }

    pub fn clear_session(&mut self, server: &str) {
        self.sessions.retain(|s| s.server != server);
    }
}

/// Random 32-hex-digit password for the local solo account.
pub fn random_password() -> String {
    use std::hash::{BuildHasher, Hasher};
    (0..2)
        .map(|_| {
            let mut h = std::collections::hash_map::RandomState::new().build_hasher();
            h.write_u128(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or(0),
            );
            format!("{:016x}", h.finish())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("openspace-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn portable_detection() {
        let d = tmp("portable");
        assert_eq!(portable_root(&d), None);
        std::fs::write(d.join("portable.txt"), "").unwrap();
        assert_eq!(portable_root(&d), Some(d.join("data")));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn settings_roundtrip_and_recent() {
        let d = tmp("settings");
        let dirs = Dirs {
            config: d.clone(),
            data: d.clone(),
            portable: true,
        };
        let mut s = Settings::load(&dirs);
        for i in 0..12 {
            s.remember_server(&format!("host{i}:1"));
        }
        s.set_session("host1:1", "bob", "tok");
        s.save(&dirs);
        let s2 = Settings::load(&dirs);
        assert_eq!(s, s2);
        assert_eq!(s2.recent_servers.len(), 8);
        assert_eq!(s2.recent_servers[0], "host11:1");
        assert_eq!(s2.session_for("host1:1").unwrap().token, "tok");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn passwords_differ() {
        assert_ne!(random_password(), random_password());
        assert_eq!(random_password().len(), 32);
    }
}
