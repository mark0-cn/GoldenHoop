//! Opt-in interactive users for supervised container images. The ordinary
//! command slot remains UID 1000. Every attached shell or display has a
//! different unprivileged process owner and shares only the workspace group.
//! Guest task accounting and cgroup ownership retain their existing contract.
use std::{
    io,
    os::unix::fs::MetadataExt,
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, Ordering},
    },
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

const FIRST: u32 = 23000;
const SLOTS: usize = 4;
const MARKER: &str = "/etc/goldenhoop/interactive-users";

pub(super) struct SessionUsers {
    available: Arc<Semaphore>,
    users: Mutex<Vec<u32>>,
    active: AtomicU32,
}
impl SessionUsers {
    fn new() -> Self {
        Self {
            available: Arc::new(Semaphore::new(SLOTS)),
            active: AtomicU32::new(0),
            users: Mutex::new((FIRST..FIRST + SLOTS as u32).rev().collect()),
        }
    }
    pub(super) fn configured() -> io::Result<Option<Self>> {
        let path = Path::new(MARKER);
        match path.symlink_metadata() {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
            Ok(m) if !m.is_file() || m.uid() != 0 || m.mode() & 0o022 != 0 || m.len() != 3 => {
                return Err(io::Error::other("invalid interactive user policy file"));
            }
            Ok(_) => (),
        }
        if path.canonicalize()? != path || std::fs::read(path)? != b"v1\n" {
            return Err(io::Error::other("invalid interactive user policy"));
        }
        for parent in path.ancestors().skip(1) {
            let m = parent.symlink_metadata()?;
            if m.uid() != 0 || m.mode() & 0o022 != 0 {
                return Err(io::Error::other(
                    "untrusted interactive user policy directory",
                ));
            }
        }
        Ok(Some(Self::new()))
    }
    /// Only identities leased by this agent may own additional listeners.
    /// Quarantined identities stay unavailable even when a process survives.
    pub(super) fn is_active(&self, uid: u32) -> bool {
        (FIRST..FIRST + SLOTS as u32).contains(&uid)
            && self.active.load(Ordering::Acquire) & (1 << (uid - FIRST)) != 0
    }
    pub(super) async fn take(&self) -> User<'_> {
        let permit = self
            .available
            .clone()
            .acquire_owned()
            .await
            .expect("private session semaphore");
        let uid = self
            .users
            .lock()
            .expect("session users")
            .pop()
            .expect("reserved session user");
        self.active.fetch_or(1 << (uid - FIRST), Ordering::Release);
        User {
            pool: self,
            uid,
            permit: Some(permit),
            busy: false,
        }
    }
}

pub(super) struct User<'a> {
    pool: &'a SessionUsers,
    pub(super) uid: u32,
    permit: Option<OwnedSemaphorePermit>,
    pub(super) busy: bool,
}

impl Drop for User<'_> {
    fn drop(&mut self) {
        self.pool
            .active
            .fetch_and(!(1 << (self.uid - FIRST)), Ordering::Release);
        if self.busy {
            // An aborted task or uncertain descendant cleanup quarantines
            // this identity until the entire sandbox has been collected.
            if let Some(permit) = self.permit.take() {
                permit.forget();
            }
        } else {
            self.pool
                .users
                .lock()
                .expect("session users")
                .push(self.uid);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn separate_sessions_reuse_only_confirmed_clean_users() {
        let slots = SessionUsers::new();
        let mut first = slots.take().await;
        let a = first.uid;
        first.busy = true;
        let next = slots.take().await;
        let b = next.uid;
        assert_ne!(a, b);
        assert!(slots.is_active(a) && slots.is_active(b));
        drop(first);
        assert!(!slots.is_active(a) && slots.is_active(b));
        drop(next);
        assert!(!slots.is_active(b));
        assert_eq!(slots.available.available_permits(), SLOTS - 1);
        let reopened = slots.take().await;
        assert_eq!(reopened.uid, b);
        assert_ne!(a, reopened.uid);
    }
}
