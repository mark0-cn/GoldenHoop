use crate::error;
use chacha20poly1305::{
    XChaCha20Poly1305, XNonce,
    aead::{Aead, KeyInit, Payload},
};
use goldenhoop_protocol::{ApiError, ErrorCode};
use hmac::{Hmac, Mac};
use sha2_11::Sha256;
use std::{
    io::{Read, Write},
    path::Path,
    sync::Arc,
};
use uuid::Uuid;
use zeroize::Zeroizing;

/// A shared, 256-bit host key for authenticated encryption and private fingerprints.
///
/// Clones share the same key allocation, which is zeroized when its final owner drops.
#[derive(Clone)]
pub struct VaultKey(Arc<Zeroizing<[u8; 32]>>);

/// An encrypted value produced by [`VaultKey::seal`], suitable for persistence.
///
/// Store its authenticated identity and revision separately from this value.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sealed {
    /// Random XChaCha20-Poly1305 nonce generated for this encryption.
    pub nonce: [u8; 24],
    /// Encrypted bytes followed by the authentication tag.
    pub ciphertext: Vec<u8>,
}

fn private_read_options() -> std::fs::OpenOptions {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // Inspect the opened descriptor without blocking on a FIFO or following a final symlink.
        options.custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK);
    }
    options
}

#[cfg(unix)]
fn owned_and_private(metadata: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    // SAFETY: geteuid takes no arguments and returns the process's effective user ID.
    let owner = unsafe { libc::geteuid() };
    metadata.mode() & 0o077 == 0 && metadata.uid() == owner
}

/// Read at most 1 MiB of private configuration into a buffer zeroized on drop.
///
/// Supply a path under a directory controlled by the operator. On Unix, the
/// final component must not be a symlink and the opened file must belong to
/// the effective user with all group and other permissions cleared. Other
/// platforms check the opened file type and size. Restrict access using OS ACLs.
///
/// # Errors
///
/// Returns [`ErrorCode::Forbidden`] for an unreadable, nonregular, oversized,
/// or insecure file under the checks above.
pub fn read_private_config(path: &Path) -> Result<Zeroizing<Vec<u8>>, ApiError> {
    let unavailable = || {
        error(
            ErrorCode::Forbidden,
            "private credential configuration is unavailable or unsafe",
        )
    };
    let file = private_read_options()
        .open(path)
        .map_err(|_| unavailable())?;
    let metadata = file.metadata().map_err(|_| unavailable())?;
    if !metadata.is_file() || metadata.len() > 1024 * 1024 {
        return Err(unavailable());
    }
    #[cfg(unix)]
    if !owned_and_private(&metadata) {
        return Err(unavailable());
    }
    let mut bytes = Zeroizing::new(Vec::new());
    file.take(1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| unavailable())?;
    if bytes.len() > 1024 * 1024 {
        return Err(unavailable());
    }
    Ok(bytes)
}

impl VaultKey {
    /// Import 32 secret bytes from a trusted key source, such as a secret manager.
    ///
    /// The caller is responsible for generating the original bytes securely
    /// and protecting any copies outside this object.
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(Arc::new(Zeroizing::new(bytes)))
    }

    /// Load an existing host key from a regular file containing exactly 32 bytes.
    ///
    /// On Unix, the final path component must not be a symlink, the effective
    /// user must own the file, and group/other permission bits must be clear.
    /// On other platforms symlinks can be followed and file ACLs are not
    /// inspected. Provision the key under a trusted directory with an
    /// appropriate ACL. See [`Self::create`] for first-time provisioning.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorCode::Forbidden`] if opening, validating or reading the key fails.
    pub fn open(path: &Path) -> Result<Self, ApiError> {
        let mut file = private_read_options()
            .open(path)
            .map_err(|_| error(ErrorCode::Forbidden, "private vault key is unavailable"))?;
        let metadata = file.metadata().map_err(|_| {
            error(
                ErrorCode::Forbidden,
                "private vault key cannot be inspected",
            )
        })?;
        if !metadata.is_file() || metadata.len() != 32 {
            return Err(error(
                ErrorCode::Forbidden,
                "vault key must be a regular 32-byte file",
            ));
        }
        #[cfg(unix)]
        if !owned_and_private(&metadata) {
            return Err(error(
                ErrorCode::Forbidden,
                "vault key must be private and owned by this service",
            ));
        }
        let mut key = Zeroizing::new([0; 32]);
        file.read_exact(key.as_mut())
            .map_err(|_| error(ErrorCode::Forbidden, "private vault key cannot be read"))?;
        let mut extra = [0];
        if file
            .read(&mut extra)
            .map_err(|_| error(ErrorCode::Forbidden, "private vault key cannot be read"))?
            != 0
        {
            return Err(error(ErrorCode::Forbidden, "vault key changed during read"));
        }
        Ok(Self(Arc::new(key)))
    }

    /// Generate a host key in a new file and sync its contents to storage.
    ///
    /// Provision once in an existing trusted directory. On Unix this requests
    /// mode `0600`. On other platforms configure the directory ACL before creation.
    ///
    /// # Errors
    ///
    /// An existing path or open failure returns [`ErrorCode::Forbidden`].
    /// Randomness, write and sync failures return [`ErrorCode::Internal`]. A
    /// write or sync failure can leave a file requiring operator inspection.
    pub fn create(path: &Path) -> Result<(), ApiError> {
        let mut key = Zeroizing::new([0; 32]);
        getrandom::fill(key.as_mut())
            .map_err(|_| error(ErrorCode::Internal, "system randomness is unavailable"))?;
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
        }
        let mut file = options.open(path).map_err(|_| {
            error(
                ErrorCode::Forbidden,
                "cannot create a new private vault key",
            )
        })?;
        file.write_all(key.as_ref())
            .and_then(|()| file.sync_all())
            .map_err(|_| error(ErrorCode::Internal, "vault key creation is incomplete"))
    }

    fn context(installation: Uuid, sandbox: Uuid, binding: Uuid, revision: u64) -> Vec<u8> {
        let mut value = b"GoldenHoop credential v1\0".to_vec();
        value.extend_from_slice(installation.as_bytes());
        value.extend_from_slice(sandbox.as_bytes());
        value.extend_from_slice(binding.as_bytes());
        value.extend_from_slice(&revision.to_be_bytes());
        value
    }

    /// Encrypt up to 64 KiB with a fresh nonce and authenticate its ownership and revision.
    ///
    /// Installation ID, sandbox ID, binding ID and positive revision are
    /// authenticated as associated data. Re-encrypt when moving a secret to a
    /// different identity or revision.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorCode::InvalidRequest`] for revision zero or oversized
    /// plaintext, and [`ErrorCode::Internal`] if encryption or OS randomness fails.
    ///
    /// # Examples
    ///
    /// ```
    /// use goldenhoop_credentials::VaultKey;
    /// use uuid::Uuid;
    ///
    /// // A private temporary directory represents a fresh installation.
    /// let directory = tempfile::tempdir()?;
    /// let path = directory.path().join("vault.key");
    /// VaultKey::create(&path)?;
    /// let key = VaultKey::open(&path)?;
    /// let (installation, sandbox, binding) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
    /// let sealed = key.seal(installation, sandbox, binding, 1, b"example token")?;
    /// let value = key.unseal(installation, sandbox, binding, 1, &sealed)?;
    /// assert_eq!(value.as_slice(), b"example token");
    /// assert!(key.unseal(installation, sandbox, binding, 2, &sealed).is_err());
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn seal(
        &self,
        installation: Uuid,
        sandbox: Uuid,
        binding: Uuid,
        revision: u64,
        plaintext: &[u8],
    ) -> Result<Sealed, ApiError> {
        if plaintext.len() > 64 * 1024 || revision == 0 {
            return Err(error(
                ErrorCode::InvalidRequest,
                "invalid secret size or revision",
            ));
        }
        let cipher = XChaCha20Poly1305::new_from_slice(self.0.as_ref().as_ref())
            .map_err(|_| error(ErrorCode::Internal, "vault encryption is unavailable"))?;
        let mut nonce = [0; 24];
        getrandom::fill(&mut nonce)
            .map_err(|_| error(ErrorCode::Internal, "system randomness is unavailable"))?;
        let ciphertext = cipher
            .encrypt(
                &XNonce::from(nonce),
                Payload {
                    msg: plaintext,
                    aad: &Self::context(installation, sandbox, binding, revision),
                },
            )
            .map_err(|_| error(ErrorCode::Internal, "vault encryption failed"))?;
        Ok(Sealed { nonce, ciphertext })
    }

    /// Authenticate and decrypt a value into a buffer zeroized on drop.
    ///
    /// Supply the original key and exactly the four context values used with
    /// [`Self::seal`]. Check the expected current revision in your store first.
    /// An older valid ciphertext still authenticates under its original context.
    ///
    /// # Errors
    ///
    /// A different identity, revision, key, nonce, or damaged or oversized
    /// ciphertext returns [`ErrorCode::Forbidden`].
    pub fn unseal(
        &self,
        installation: Uuid,
        sandbox: Uuid,
        binding: Uuid,
        revision: u64,
        sealed: &Sealed,
    ) -> Result<Zeroizing<Vec<u8>>, ApiError> {
        if sealed.ciphertext.len() > 64 * 1024 + 16 {
            return Err(error(ErrorCode::Forbidden, "invalid encrypted secret"));
        }
        let cipher = XChaCha20Poly1305::new_from_slice(self.0.as_ref().as_ref())
            .map_err(|_| error(ErrorCode::Internal, "vault encryption is unavailable"))?;
        cipher
            .decrypt(
                &XNonce::from(sealed.nonce),
                Payload {
                    msg: &sealed.ciphertext,
                    aad: &Self::context(installation, sandbox, binding, revision),
                },
            )
            .map(Zeroizing::new)
            .map_err(|_| {
                error(
                    ErrorCode::Forbidden,
                    "credential identity or ciphertext authentication failed",
                )
            })
    }

    /// Compute a lowercase hex HMAC-SHA-256 for private equality checks.
    ///
    /// Use a stable application-specific context: comparison is meaningful
    /// only for the same key and context. This operation does not encrypt the value.
    pub fn fingerprint(&self, context: &[u8], value: &[u8]) -> Result<String, ApiError> {
        let mut mac = <Hmac<Sha256> as hmac::KeyInit>::new_from_slice(self.0.as_ref().as_ref())
            .map_err(|_| error(ErrorCode::Internal, "vault fingerprint is unavailable"))?;
        mac.update(b"GoldenHoop credential fingerprint v1\0");
        mac.update(&(context.len() as u64).to_be_bytes());
        mac.update(context);
        mac.update(value);
        Ok(mac
            .finalize()
            .into_bytes()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect())
    }
}
