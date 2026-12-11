//! Atomic, owner-private replacement for AI state and index files.
//!
//! The temporary file is created with `create_new` in the target directory, so
//! a pre-existing file or symlink cannot redirect the write, and it is renamed
//! over the target only after the bytes are flushed. This is not a sandbox: the
//! containing directory must still be trusted enough that another user cannot
//! rename the target between the write and the caller's next read.

use super::provider::{AI_E_IO, AiError};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Writes `bytes` to `path` through a unique same-directory temporary file.
/// The temporary file is mode `0600` on Unix.
pub(crate) fn write_private_atomic(path: &Path, bytes: &[u8]) -> Result<(), AiError> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let mut last_error = None;
    for attempt in 0..32 {
        let temporary = parent.join(format!(
            ".vantyx-ai-{}-{stamp}-{attempt}.tmp",
            std::process::id()
        ));
        let file = match open_new(&temporary) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                last_error = Some(error);
                continue;
            }
            Err(error) => return Err(io_error("create", &temporary, error)),
        };
        return finish(file, &temporary, path, bytes);
    }
    let detail = last_error
        .map(|error| format!(": {error}"))
        .unwrap_or_default();
    Err(AiError::new(
        AI_E_IO,
        format!(
            "cannot create a unique temporary file for `{}`{detail}",
            path.display()
        ),
    ))
}

fn open_new(path: &PathBuf) -> std::io::Result<fs::File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

fn finish(mut file: fs::File, temporary: &Path, path: &Path, bytes: &[u8]) -> Result<(), AiError> {
    let result = (|| {
        file.write_all(bytes)
            .map_err(|error| io_error("write", temporary, error))?;
        file.sync_all()
            .map_err(|error| io_error("sync", temporary, error))?;
        drop(file);
        fs::rename(temporary, path).map_err(|error| io_error("replace", path, error))
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

fn io_error(action: &str, path: &Path, error: std::io::Error) -> AiError {
    AiError::new(
        AI_E_IO,
        format!("failed to {action} `{}`: {error}", path.display()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    fn temp_dir() -> PathBuf {
        let directory = std::env::temp_dir().join(format!(
            "vantyx-ai-atomic-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&directory).unwrap();
        directory
    }

    #[test]
    fn writes_and_replaces_the_target() {
        let directory = temp_dir();
        let path = directory.join("state.json");
        write_private_atomic(&path, b"first").unwrap();
        write_private_atomic(&path, b"second").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"second");
        let entries = fs::read_dir(&directory).unwrap().count();
        assert_eq!(entries, 1, "temporary files must not be left behind");
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    #[cfg(unix)]
    fn ignores_a_legacy_predictable_temporary_symlink() {
        use std::os::unix::fs::symlink;
        let directory = temp_dir();
        let path = directory.join("state.json");
        let victim = directory.join("victim.txt");
        fs::write(&victim, b"do not touch").unwrap();
        // The previous implementation used this exact predictable name and
        // opened it with truncate(true), following a planted symlink.
        let legacy = directory.join(format!(".state.json.{}.tmp", std::process::id()));
        symlink(&victim, &legacy).unwrap();

        write_private_atomic(&path, b"new state").unwrap();
        assert_eq!(fs::read(&victim).unwrap(), b"do not touch");
        assert_eq!(fs::read(&path).unwrap(), b"new state");
        assert!(
            fs::symlink_metadata(&legacy)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    #[cfg(unix)]
    fn replaces_a_target_symlink_instead_of_writing_through_it() {
        use std::os::unix::fs::symlink;
        let directory = temp_dir();
        let victim = directory.join("victim.txt");
        let path = directory.join("state.json");
        fs::write(&victim, b"do not touch").unwrap();
        symlink(&victim, &path).unwrap();

        write_private_atomic(&path, b"new state").unwrap();
        assert_eq!(fs::read(&victim).unwrap(), b"do not touch");
        assert!(
            !fs::symlink_metadata(&path)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(fs::read(&path).unwrap(), b"new state");
        let _ = fs::remove_dir_all(&directory);
    }
}
