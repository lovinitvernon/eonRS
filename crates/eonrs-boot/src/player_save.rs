use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

use eonrs_runtime::hle::Os;
use serde::{Deserialize, Serialize};

#[derive(Default, Serialize, Deserialize)]
struct SaveState {
    files: BTreeMap<String, Vec<u8>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    secure_values: BTreeMap<u32, u64>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    directories: BTreeSet<String>,
    formatted: bool,
    ext_created: bool,
    format: [u32; 4],
    ext_format: [u32; 4],
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn player_snapshot_round_trips_and_locks_until_session_ends() {
        let directory = std::env::temp_dir().join(format!(
            "eonrs-save-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        let path = directory.join("save.json");
        let mut os = Os::new(&Default::default(), &[]);
        let snapshot = PlayerSave::load(&path, &mut os).unwrap();
        assert!(!path.exists());
        assert!(PlayerSave::load(&path, &mut os).is_err());
        os.save_formatted = true;
        os.ext_save_created = true;
        os.save_format = [8, 1, 2, 0];
        os.save.insert("main".into(), vec![1, 2, 3]);
        os.save.insert("ext:icon".into(), vec![4]);
        os.save_secure_values.insert(0x1000, 0x0123_4567_89AB_CDEF);
        os.save_directories.insert("ext:/test".into());
        snapshot.store(&os).unwrap();

        let mut reloaded = Os::new(&Default::default(), &[]);
        let snapshot = PlayerSave::load(&path, &mut reloaded).unwrap();
        assert_eq!(os.save, reloaded.save);
        assert_eq!(os.save_secure_values, reloaded.save_secure_values);
        assert_eq!(os.save_directories, reloaded.save_directories);
        assert_eq!(os.save_format, reloaded.save_format);
        assert!(reloaded.save_formatted && reloaded.ext_save_created);
        reloaded.save.insert("main".into(), vec![5]);
        snapshot.store(&reloaded).unwrap();
        let snapshot = PlayerSave::load(&path, &mut os).unwrap();
        assert_eq!(os.save["main"], [5]);
        drop(snapshot);

        fs::write(&path, b"broken").unwrap();
        assert!(PlayerSave::load(&path, &mut os).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"broken");
        fs::remove_file(path).unwrap();
        fs::remove_file(directory.join("save.lock")).unwrap();
        fs::remove_dir(directory).unwrap();
    }
}

pub(crate) struct PlayerSave {
    path: PathBuf,
    _lock: File,
    original: Vec<u8>,
}

impl PlayerSave {
    pub(crate) fn load(path: &Path, os: &mut Os) -> io::Result<Self> {
        fs::create_dir_all(path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new(".")))?;
        let lock = OpenOptions::new().read(true).write(true).create(true).truncate(false)
            .open(path.with_extension("lock"))?;
        lock.try_lock().map_err(|e| io::Error::new(io::ErrorKind::WouldBlock, e))?;
        let state = match File::open(path) {
            Ok(file) => serde_json::from_reader(file.take(64 * 1024 * 1024))?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => SaveState::default(),
            Err(e) => return Err(e),
        };
        let original = serde_json::to_vec(&state)?;
        os.save = state.files;
        os.save_secure_values = state.secure_values;
        os.save_directories = state.directories;
        os.save_formatted = state.formatted;
        os.ext_save_created = state.ext_created;
        os.save_format = state.format;
        os.ext_format = state.ext_format;
        Ok(Self { path: path.to_owned(), _lock: lock, original })
    }

    pub(crate) fn store(self, os: &Os) -> io::Result<()> {
        let state = SaveState {
            files: os.save.clone(),
            secure_values: os.save_secure_values.clone(),
            directories: os.save_directories.clone(),
            formatted: os.save_formatted,
            ext_created: os.ext_save_created,
            format: os.save_format,
            ext_format: os.ext_format,
        };
        let bytes = serde_json::to_vec(&state)?;
        if bytes == self.original {
            return Ok(());
        }
        if bytes.len() >= 64 * 1024 * 1024 {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "player save exceeds the snapshot limit"));
        }
        let temporary = self.path.with_extension("pending");
        let mut file = File::create(&temporary)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(temporary, &self.path)
    }
}
