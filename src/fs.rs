//! File helpers every app ended up writing: atomic writes, forgiving JSON
//! loads, and moving files an older version kept somewhere else.

use std::io;
use std::path::{Path, PathBuf};

/// Write `bytes` to `path` so readers see the old file or the new one, never half
/// of one: write a hidden sibling, flush it to disk, rename it over `path`.
/// Creates the parent folder.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    use std::io::Write as _;

    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = tmp_sibling(path);
    let result = (|| {
        let mut file = std::fs::File::create(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        // Replaces an existing file on every platform (MoveFileEx with
        // REPLACE_EXISTING on Windows).
        std::fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

fn tmp_sibling(path: &Path) -> PathBuf {
    let name = path.file_name().map(|n| n.to_string_lossy()).unwrap_or_default();
    path.with_file_name(format!(".{name}.{}.tmp", std::process::id()))
}

/// Load JSON into `T`; a missing file gives `T::default()`, and so does a broken
/// one (logged). Settings corruption must never brick an app.
#[cfg(feature = "json")]
pub fn load_json<T: serde::de::DeserializeOwned + Default>(path: &Path) -> T {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            tracing::warn!(%error, path = %path.display(), "unreadable JSON; using defaults");
            T::default()
        }),
        Err(e) if e.kind() == io::ErrorKind::NotFound => T::default(),
        Err(error) => {
            tracing::warn!(%error, path = %path.display(), "could not read; using defaults");
            T::default()
        }
    }
}

/// [`load_json`] for what the user made: a broken file is first moved aside to
/// `<name>.bad-<unix seconds>`, so the next save cannot overwrite it.
#[cfg(feature = "json")]
pub fn load_json_or_set_aside<T: serde::de::DeserializeOwned + Default>(path: &Path) -> T {
    let Ok(bytes) = std::fs::read(path) else {
        return T::default();
    };
    serde_json::from_slice(&bytes).unwrap_or_else(|error| {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let aside = with_suffix(path, &format!(".bad-{secs}"));
        match std::fs::rename(path, &aside) {
            Ok(()) => tracing::warn!(%error, path = %path.display(), aside = %aside.display(),
                "unreadable JSON moved aside; using defaults"),
            Err(r) => tracing::warn!(%error, path = %path.display(), rename_error = %r,
                "unreadable JSON could not be moved aside; using defaults"),
        }
        T::default()
    })
}

/// Pretty JSON, written with [`atomic_write`].
#[cfg(feature = "json")]
pub fn save_json<T: serde::Serialize + ?Sized>(path: &Path, value: &T) -> io::Result<()> {
    let bytes = serde_json::to_vec_pretty(value).map_err(io::Error::other)?;
    atomic_write(path, &bytes)
}

/// SQLite keeps these beside a database; they move with it.
const COMPANIONS: &[&str] = &["-wal", "-shm", "-journal"];

/// Move a file or folder from where an older version kept it (`old`) to `new`.
///
/// Nothing happens, and `Ok(false)` comes back, when `old` doesn't exist or `new`
/// already does (the new place wins; the old one is left alone). A file brings
/// SQLite's `-wal`, `-shm` and `-journal` files with it. Across drives it copies
/// then deletes.
pub fn adopt(old: &Path, new: &Path) -> io::Result<bool> {
    if !old.exists() || new.exists() {
        return Ok(false);
    }
    if let Some(parent) = new.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if old.is_file() {
        for suffix in COMPANIONS {
            let companion = with_suffix(old, suffix);
            if companion.exists() {
                move_path(&companion, &with_suffix(new, suffix))?;
            }
        }
    }
    move_path(old, new)?;
    tracing::info!(from = %old.display(), to = %new.display(), "moved to the new location");
    Ok(true)
}

fn move_path(from: &Path, to: &Path) -> io::Result<()> {
    match std::fs::rename(from, to) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::CrossesDevices => {
            copy_recursive(from, to)?;
            if from.is_dir() {
                std::fs::remove_dir_all(from)
            } else {
                std::fs::remove_file(from)
            }
        }
        Err(e) => Err(e),
    }
}

fn copy_recursive(from: &Path, to: &Path) -> io::Result<()> {
    if from.is_dir() {
        std::fs::create_dir_all(to)?;
        for entry in std::fs::read_dir(from)? {
            let entry = entry?;
            copy_recursive(&entry.path(), &to.join(entry.file_name()))?;
        }
        Ok(())
    } else {
        std::fs::copy(from, to).map(|_| ())
    }
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atomic_write_creates_overwrites_and_leaves_no_tmp() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("deep/a.txt");
        atomic_write(&path, b"one").unwrap();
        atomic_write(&path, b"two").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"two");
        let names: Vec<_> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["a.txt"]);
    }

    #[cfg(feature = "json")]
    #[test]
    fn json_roundtrip_defaults_and_set_aside() {
        #[derive(serde::Serialize, serde::Deserialize, Default, PartialEq, Debug)]
        struct S {
            n: u32,
        }
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("s.json");
        assert_eq!(load_json::<S>(&path), S::default());
        save_json(&path, &S { n: 7 }).unwrap();
        assert_eq!(load_json::<S>(&path), S { n: 7 });

        std::fs::write(&path, b"{ broken").unwrap();
        assert_eq!(load_json::<S>(&path), S::default());
        assert!(path.exists(), "load_json leaves a broken file alone");
        assert_eq!(load_json_or_set_aside::<S>(&path), S::default());
        assert!(!path.exists());
        let aside = std::fs::read_dir(tmp.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .find(|n| n.starts_with("s.json.bad-"));
        assert!(aside.is_some());
    }

    #[test]
    fn adopt_moves_a_database_with_companions() {
        let tmp = tempfile::tempdir().unwrap();
        let old = tmp.path().join("old/app.db");
        let new = tmp.path().join("new/app.db");
        std::fs::create_dir_all(old.parent().unwrap()).unwrap();
        std::fs::write(&old, "db").unwrap();
        std::fs::write(with_suffix(&old, "-wal"), "wal").unwrap();

        assert!(adopt(&old, &new).unwrap());
        assert_eq!(std::fs::read_to_string(&new).unwrap(), "db");
        assert_eq!(std::fs::read_to_string(with_suffix(&new, "-wal")).unwrap(), "wal");
        assert!(!old.exists());
        assert!(!adopt(&old, &new).unwrap(), "a second run does nothing");
    }

    #[test]
    fn adopt_moves_folders_and_never_overwrites() {
        let tmp = tempfile::tempdir().unwrap();
        let old = tmp.path().join("old-cache");
        let new = tmp.path().join("v/app/cache");
        std::fs::create_dir_all(old.join("x")).unwrap();
        std::fs::write(old.join("x/f"), "1").unwrap();
        assert!(adopt(&old, &new).unwrap());
        assert_eq!(std::fs::read_to_string(new.join("x/f")).unwrap(), "1");

        std::fs::create_dir_all(&old).unwrap();
        assert!(!adopt(&old, &new).unwrap());
        assert!(old.exists(), "the old one is left alone when the new one exists");
    }
}
