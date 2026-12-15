//! Process-local metadata locks used during quota checks and snapshot operations.
use std::fs::File;

/// A concurrent spawn can inherit an open file description until exec, even
/// with CLOEXEC. Closing only the parent descriptor can keep a completed
/// operation locked. Use this guard only for files that are never handed off.
/// The supervisor and transferable rootfs readers rely on last-close semantics.
pub(crate) struct ProcessLock {
    file: File,
    owner: u32,
}

impl ProcessLock {
    /// Take a locked, independently opened descriptor until this owner drops it.
    pub(crate) fn held(file: File) -> Self {
        Self {
            file,
            owner: std::process::id(),
        }
    }

    /// Inspect the pinned file without passing its lock to another process.
    pub(crate) fn file(&self) -> &File {
        &self.file
    }
}

impl Drop for ProcessLock {
    fn drop(&mut self) {
        // In a fork child, close only its copy. The parent still owns the
        // critical section. If explicit unlock fails, close still runs.
        if std::process::id() == self.owner {
            let _ = fs2::FileExt::unlock(&self.file);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io;

    #[test]
    fn process_guard_releases_its_transaction_even_with_a_spawn_duplicate() {
        for exclusive in [false, true] {
            let current = tempfile::NamedTempFile::new().unwrap();
            let next = current.reopen().unwrap();
            let locked = current.reopen().unwrap();
            if exclusive {
                fs2::FileExt::try_lock_exclusive(&locked).unwrap();
            } else {
                fs2::FileExt::try_lock_shared(&locked).unwrap();
            }
            let guard = ProcessLock::held(locked);
            let duplicate = guard.file().try_clone().unwrap();
            // Dropping an inherited copy must not unlock its parent's transaction.
            drop(ProcessLock {
                file: duplicate.try_clone().unwrap(),
                owner: guard.owner.wrapping_add(1),
            });
            assert_eq!(
                fs2::FileExt::try_lock_exclusive(&next).unwrap_err().kind(),
                io::ErrorKind::WouldBlock
            );
            drop(guard);
            fs2::FileExt::try_lock_exclusive(&next).unwrap();
            drop(duplicate);
            assert_eq!(
                fs2::FileExt::try_lock_shared(current.as_file())
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::WouldBlock
            );
        }
    }
}
