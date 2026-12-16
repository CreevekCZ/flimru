use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use tempfile::NamedTempFile;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SavedDevice {
    pub id: String,
    pub name: String,
    pub platform: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct State {
    #[serde(default)]
    pub favorites: Vec<SavedDevice>,
    #[serde(default)]
    pub last_device: Option<String>,
    #[serde(default)]
    pub last_config: Option<String>,
}

pub fn default_path() -> Result<PathBuf> {
    // Keep the storage identity stable across the rename to Flimru so existing
    // favorites and last selections continue to load without copying user data.
    let project_dirs = ProjectDirs::from("dev", "flutter-run-tui", "flutter-run-tui")
        .context("could not determine the platform config directory")?;
    Ok(project_dirs.config_dir().join("state.json"))
}

pub fn load(path: &Path) -> Result<State> {
    let mut options = fs::File::options();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // A FIFO supplied as --state must not stall the owner handshake.
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file = match options.open(path) {
        Ok(file) => file,
        Err(error)
            if error.kind() == std::io::ErrorKind::NotFound && path.symlink_metadata().is_err() =>
        {
            return Ok(State::default());
        }
        Err(error) => {
            return Err(error)
                .with_context(|| format!("failed to read state file {}", path.display()));
        }
    };
    ensure!(
        file.metadata()?.is_file(),
        "Expected a regular state file at {}",
        path.display()
    );
    let mut contents = Vec::new();
    file.take(MAX_STATE_BYTES + 1)
        .read_to_end(&mut contents)
        .with_context(|| format!("failed to read state file {}", path.display()))?;
    ensure!(
        contents.len() as u64 <= MAX_STATE_BYTES,
        "State file exceeds 4 MiB"
    );
    serde_json::from_slice(&contents)
        .with_context(|| format!("failed to parse state file {}", path.display()))
}

const MAX_STATE_BYTES: u64 = 4 * 1024 * 1024;

fn state_parent(path: &Path) -> Result<&Path> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)
        .with_context(|| format!("failed to create state directory {}", parent.display()))?;
    Ok(parent)
}

/// Other workspaces may share these favorites for hours. Merge only the
/// requested change into the latest state under a stable directory lock.
/// The state file itself is atomically replaced and cannot serve as a lock.
pub fn update(path: &Path, edit: impl FnOnce(&mut State)) -> Result<State> {
    let target;
    let path = if path.is_symlink() {
        target = path
            .canonicalize()
            .context("Could not resolve the state file link")?;
        target.as_path()
    } else {
        path
    };
    #[cfg(unix)]
    let _guard = {
        use std::{
            fs::TryLockError,
            time::{Duration, Instant},
        };
        let directory = fs::File::open(state_parent(path)?)?;
        let deadline = Instant::now() + Duration::from_millis(250);
        loop {
            match directory.try_lock() {
                Ok(()) => break,
                Err(TryLockError::WouldBlock) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(error) => return Err(error).context("Could not lock the state directory"),
            }
        }
        directory
    };
    let mut current = load(path)?;
    edit(&mut current);
    save(path, &current)?;
    Ok(current)
}

pub fn save(path: &Path, state: &State) -> Result<()> {
    let parent = state_parent(path)?;

    let mut temporary = NamedTempFile::new_in(parent).with_context(|| {
        format!(
            "failed to create temporary state file in {}",
            parent.display()
        )
    })?;
    serde_json::to_writer_pretty(&mut temporary, state).context("failed to serialize state")?;
    temporary
        .write_all(b"\n")
        .context("failed to finish serializing state")?;
    temporary.flush().context("failed to flush state file")?;
    ensure!(
        temporary.as_file().metadata()?.len() <= MAX_STATE_BYTES,
        "State file exceeds 4 MiB"
    );
    temporary
        .as_file()
        .sync_all()
        .context("failed to sync temporary state file")?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        fs::set_permissions(temporary.path(), fs::Permissions::from_mode(0o600))
            .context("failed to set state file permissions")?;
    }

    temporary
        .persist(path)
        .map_err(|error| error.error)
        .with_context(|| format!("failed to replace state file {}", path.display()))?;
    Ok(())
}

impl State {
    pub fn is_favorite(&self, id: &str) -> bool {
        self.favorites.iter().any(|device| device.id == id)
    }

    pub fn toggle_favorite(&mut self, device: SavedDevice) -> bool {
        if let Some(index) = self
            .favorites
            .iter()
            .position(|saved_device| saved_device.id == device.id)
        {
            self.favorites.remove(index);
            false
        } else {
            self.favorites.push(device);
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn device(id: &str) -> SavedDevice {
        SavedDevice {
            id: id.to_owned(),
            name: format!("Device {id}"),
            platform: "ios".to_owned(),
        }
    }

    #[test]
    fn save_and_load_roundtrip() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("state.json");
        let expected = State {
            favorites: vec![device("simulator-1")],
            last_device: Some("simulator-1".to_owned()),
            last_config: Some("debug".to_owned()),
        };

        save(&path, &expected).unwrap();

        assert_eq!(load(&path).unwrap().favorites, expected.favorites);
        assert_eq!(load(&path).unwrap().last_device, expected.last_device);
        assert_eq!(load(&path).unwrap().last_config, expected.last_config);
    }

    #[test]
    fn missing_file_loads_default() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("missing.json");

        assert_eq!(load(&path).unwrap().favorites, Vec::new());
        assert!(load(&path).unwrap().last_device.is_none());
        assert!(load(&path).unwrap().last_config.is_none());
    }

    #[test]
    fn corrupt_file_returns_error_and_is_preserved() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("state.json");
        let corrupt = b"{ not valid json";
        fs::write(&path, corrupt).unwrap();

        let error = load(&path).unwrap_err();

        assert!(error.to_string().contains("failed to parse state file"));
        assert_eq!(fs::read(&path).unwrap(), corrupt);
        assert!(update(&path, |state| state.last_config = Some("Debug".into())).is_err());
        assert_eq!(fs::read(&path).unwrap(), corrupt);
    }

    #[cfg(unix)]
    #[test]
    fn concurrent_workspace_changes_merge_and_preserve_links() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("state.json");
        let link = directory.path().join("state-link");
        save(&path, &State::default()).unwrap();
        std::os::unix::fs::symlink(&path, &link).unwrap();
        std::thread::scope(|scope| {
            scope.spawn(|| update(&path, |s| s.favorites.push(device("phone"))).unwrap());
            scope.spawn(|| update(&link, |s| s.last_config = Some("Debug".into())).unwrap());
        });
        assert!(link.is_symlink());
        let state = load(&path).unwrap();
        assert_eq!(state.last_config.as_deref(), Some("Debug"));
        assert!(state.is_favorite("phone"));
        fs::remove_file(&path).unwrap();
        assert!(update(&link, |_| {}).is_err());
        assert!(link.is_symlink());
    }

    #[test]
    fn favorite_toggling_is_keyed_by_id() {
        let mut state = State::default();
        let first = device("simulator-1");
        let replacement = SavedDevice {
            name: "Renamed".to_owned(),
            platform: "android".to_owned(),
            ..first.clone()
        };

        assert!(state.toggle_favorite(first));
        assert!(state.is_favorite("simulator-1"));
        assert!(!state.toggle_favorite(replacement));
        assert!(!state.is_favorite("simulator-1"));
        assert!(state.favorites.is_empty());
    }

    #[test]
    fn missing_fields_use_defaults() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("state.json");
        fs::write(&path, "{}").unwrap();

        let state = load(&path).unwrap();
        assert!(state.favorites.is_empty());
        assert!(state.last_device.is_none());
        assert!(state.last_config.is_none());
    }
}
