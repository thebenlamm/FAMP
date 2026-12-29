//! Shared per-identity lock for the Stop hook and native Codex wake.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

pub struct StopAwaitLock {
    file: File,
}

impl StopAwaitLock {
    pub fn try_acquire(identity: &str) -> Option<Self> {
        Self::try_acquire_in(&state_dir().join("stop-await-locks"), identity)
    }

    pub fn try_acquire_native(identity: &str) -> Option<Self> {
        let mut lock = Self::try_acquire(identity)?;
        writeln!(lock.file, "native:{}", std::process::id()).ok()?;
        Some(lock)
    }

    pub fn native_holder(identity: &str) -> Option<u32> {
        let file = File::open(
            state_dir()
                .join("stop-await-locks")
                .join(format!("{identity}.lock")),
        )
        .ok()?;
        if !matches!(
            file.try_lock_shared(),
            Err(std::fs::TryLockError::WouldBlock)
        ) {
            return None;
        }
        std::io::read_to_string(file)
            .ok()?
            .trim()
            .strip_prefix("native:")?
            .parse()
            .ok()
    }

    fn try_acquire_in(root: &Path, identity: &str) -> Option<Self> {
        fs::create_dir_all(root).ok()?;
        // Keep the file on disk so contenders always lock the same inode.
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(root.join(format!("{identity}.lock")))
            .ok()?;
        match file.try_lock() {
            Ok(()) => {}
            Err(std::fs::TryLockError::WouldBlock) => {
                std::thread::sleep(std::time::Duration::from_millis(2));
                file.try_lock().ok()?;
            }
            Err(std::fs::TryLockError::Error(_)) => return None,
        }
        file.set_len(0).ok()?;
        Some(Self { file })
    }
}

fn state_dir() -> PathBuf {
    if let Ok(p) = std::env::var("XDG_STATE_HOME") {
        return PathBuf::from(p).join("famp");
    }
    if let Ok(h) = std::env::var("HOME") {
        return PathBuf::from(h).join(".local").join("state").join("famp");
    }
    PathBuf::from("/tmp/famp")
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn second_acquire_while_first_alive_returns_none() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("stop-await-locks");
        let guard = StopAwaitLock::try_acquire_in(&root, "dk");
        assert!(guard.is_some(), "first acquire should succeed");

        let second = StopAwaitLock::try_acquire_in(&root, "dk");
        assert!(
            second.is_none(),
            "second acquire while first guard is alive must return None"
        );
    }

    #[test]
    fn acquire_succeeds_again_after_drop() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("stop-await-locks");
        let guard = StopAwaitLock::try_acquire_in(&root, "dk");
        assert!(guard.is_some());
        drop(guard);

        let second = StopAwaitLock::try_acquire_in(&root, "dk");
        assert!(
            second.is_some(),
            "acquire must succeed again once the first guard is dropped"
        );
    }

    #[test]
    fn stale_pid_text_does_not_claim_kernel_lock() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("dk.lock"), std::process::id().to_string()).unwrap();
        assert!(StopAwaitLock::try_acquire_in(dir.path(), "dk").is_some());
    }
}
