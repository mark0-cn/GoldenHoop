//! Store one credential per connection in the user's OS store. Public
//! endpoint, installation and project IDs are part of the lookup key.
use super::*;
use zeroize::Zeroizing;

#[cfg(windows)]
mod platform {
    use super::*;
    use windows_sys::Win32::Security::Credentials::*;
    fn target(name: &str) -> Vec<u16> {
        format!("GoldenHoop/{name}")
            .encode_utf16()
            .chain([0])
            .collect()
    }
    pub(super) fn save(name: &str, token: &str) -> CliResult<()> {
        let mut key = target(name);
        let mut user: Vec<u16> = "GoldenHoop".encode_utf16().chain([0]).collect();
        let mut secret = Zeroizing::new(token.as_bytes().to_vec());
        let item = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: key.as_mut_ptr(),
            CredentialBlobSize: secret.len().try_into()?,
            CredentialBlob: secret.as_mut_ptr(),
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            UserName: user.as_mut_ptr(),
            ..Default::default()
        };
        // SAFETY: both terminated UTF-16 strings and the exact byte slice
        // remain alive until CredWriteW returns. No pointers are retained.
        if unsafe { CredWriteW(&item, 0) } == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        Ok(())
    }
    pub(super) fn load(name: &str) -> CliResult<Zeroizing<String>> {
        let key = target(name);
        let mut raw = std::ptr::null_mut();
        // SAFETY: key is NUL terminated and raw is an initialized out pointer.
        if unsafe { CredReadW(key.as_ptr(), CRED_TYPE_GENERIC, 0, &mut raw) } == 0 || raw.is_null()
        {
            return Err(
                "Credential unavailable in Windows Credential Manager. Pair this device again."
                    .into(),
            );
        }
        // SAFETY: successful CredReadW returns a live CREDENTIALW and
        // CredentialBlobSize bytes until the matching CredFree call.
        let result = unsafe {
            let item = &*raw;
            let value = if !item.CredentialBlob.is_null()
                && (32..=512).contains(&item.CredentialBlobSize)
            {
                let bytes = std::slice::from_raw_parts(
                    item.CredentialBlob,
                    item.CredentialBlobSize as usize,
                );
                std::str::from_utf8(bytes)
                    .ok()
                    .map(|s| Zeroizing::new(s.to_owned()))
            } else {
                None
            };
            CredFree(raw.cast());
            value
        };
        result.ok_or_else(|| "Invalid credential in OS store".into())
    }
    pub(super) fn remove(name: &str) -> CliResult<()> {
        let key = target(name);
        // SAFETY: the string is NUL terminated and valid for this call.
        if unsafe { CredDeleteW(key.as_ptr(), CRED_TYPE_GENERIC, 0) } == 0 {
            let error = std::io::Error::last_os_error();
            if error.raw_os_error() != Some(1168) {
                return Err(error.into());
            }
        }
        Ok(())
    }
}

#[cfg(not(windows))]
mod platform {
    use super::*;
    use std::process::{Command, Stdio};
    fn run(action: &str, name: &str, secret: Option<&str>) -> CliResult<Zeroizing<String>> {
        let mut cmd = Command::new("secret-tool");
        cmd.arg(action);
        if action == "store" {
            cmd.arg("--label=GoldenHoop");
        }
        let mut sub = cmd
            .args(["application", "GoldenHoop", "connection", name])
            .env_remove("GOLDENHOOP_API_TOKEN")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(
                |_| "A working Secret Service and secret-tool are required for saved connections",
            )?;
        if let Some(s) = secret {
            sub.stdin
                .take()
                .ok_or("credential input unavailable")?
                .write_all(s.as_bytes())?;
        }
        let out = sub.wait_with_output()?;
        if !out.status.success() {
            return Err("User credential store unavailable or locked".into());
        }
        Ok(Zeroizing::new(
            String::from_utf8(out.stdout).map_err(|_| "invalid credential encoding")?,
        ))
    }
    pub(super) fn save(n: &str, s: &str) -> CliResult<()> {
        run("store", n, Some(s)).map(drop)
    }
    pub(super) fn load(n: &str) -> CliResult<Zeroizing<String>> {
        run("lookup", n, None)
    }
    pub(super) fn remove(n: &str) -> CliResult<()> {
        run("clear", n, None).map(drop)
    }
}

pub fn save(p: &Profile, token: &str) -> CliResult<()> {
    platform::save(&p.target(), token)
}
pub fn load(p: &Profile) -> CliResult<Zeroizing<String>> {
    let data = platform::load(&p.target())?;
    let prefix = format!("gha_{}.", p.key_id.simple());
    if !data
        .strip_prefix(&prefix)
        .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return Err("The saved credential has changed. Re-pair this device.".into());
    }
    Ok(data)
}
pub fn remove(p: &Profile) -> CliResult<()> {
    platform::remove(&p.target())
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    #[test]
    fn private_credential_roundtrip_is_scoped_and_removed() {
        let id = format!("test-{}", Uuid::new_v4());
        let secret = Uuid::new_v4().simple().to_string();
        platform::save(&id, &secret).unwrap();
        let saved = platform::load(&id);
        platform::remove(&id).unwrap();
        assert!(saved.is_ok_and(|v| *v == secret));
        assert!(platform::load(&id).is_err());
    }
}
