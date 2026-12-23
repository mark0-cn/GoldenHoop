//! GH-Projects never falls back to the public desktop. The VM's attached
//! QEMU layer and its MBR signature are both verified. User fields are
//! transmitted separately on stdin and never become shell arguments.
use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};

const PAYLOAD: &str = include_str!("project_files.ps1");
const DISK: &str = "drive";
const STALE: &str = "stale";
const LIST: &str = "listing";

fn input(serial: Uuid, params: [&str; 5]) -> Vec<u8> {
    let signature = (serial.as_u128() as u32).max(1).to_string();
    let mut bytes = Vec::new();
    for part in std::iter::once(signature.as_str()).chain(params) {
        bytes.extend_from_slice(STANDARD.encode(part).as_bytes());
        bytes.extend_from_slice(b"\r\n");
    }
    bytes
}

fn listing(body: &str, folder: &str) -> Result<DriveListing> {
    let mut lines = body.lines();
    let mut header = lines.next().ok_or(LIST)?.split('|');
    if header.next() != Some("GH1") {
        return Err(LIST);
    }
    let drive = header
        .next()
        .filter(|s| drive::valid_drive(s))
        .ok_or(LIST)?
        .to_owned();
    let mut next = || header.next().ok_or(LIST)?.parse::<u64>().map_err(|_| LIST);
    let capacity = next()?;
    let free = next()?;
    if header.next().is_some() || capacity == 0 || free > capacity {
        return Err(LIST);
    }
    let mut entries = Vec::new();
    let mut omitted = 0;
    let mut seen = std::collections::HashSet::new();
    if lines.next_back() != Some("end") {
        return Err(LIST);
    }
    for line in lines {
        let mut parts = line.split('|');
        let directory = match parts.next() {
            Some("d") => true,
            Some("f") => false,
            _ => return Err(LIST),
        };
        let stamp = parts
            .next()
            .filter(|s| drive::valid_stamp(s))
            .ok_or(LIST)?
            .to_owned();
        let bytes = stamp
            .rsplit('-')
            .next()
            .ok_or(LIST)?
            .parse()
            .map_err(|_| LIST)?;
        let name = String::from_utf8(
            STANDARD
                .decode(parts.next().ok_or(LIST)?)
                .map_err(|_| LIST)?,
        )
        .map_err(|_| LIST)?;
        if parts.next().is_some() || !seen.insert(name.to_uppercase()) {
            return Err(LIST);
        }
        if !drive::valid_leaf(&name)
            || !folder.is_empty() && !drive::valid_path(&format!("{folder}/{name}"))
        {
            omitted += 1;
            continue;
        }
        entries.push(DriveEntry {
            name,
            directory,
            bytes,
            stamp,
        });
    }
    entries.sort_by_cached_key(|e| (!e.directory, e.name.to_lowercase()));
    let result = DriveListing {
        drive,
        capacity,
        free,
        entries,
        omitted,
    };
    if serde_json::to_vec(&result).map_err(|_| LIST)?.len() > 1000 * 1024 {
        return Err(LIST);
    }
    Ok(result)
}

impl Machine {
    fn drive_ready(&self, serial: Uuid) -> Result<u64> {
        let mb = env::var("GH_DESKTOP_UPLOAD_MIB")
            .ok()
            .and_then(|s| s.parse::<u32>().ok())
            .unwrap_or(0);
        if mb == 0 || serial.is_nil() {
            return Err(INVALID);
        }
        if self.in_progress()? || !self.active_layer(Slot::Project, serial)? {
            return Err(IDENTITY);
        }
        if !self.supports_files() {
            return Err(AGENT);
        }
        Ok(u64::from(mb) << 20)
    }
    fn volume_command(&self, serial: Uuid, fields: [&str; 5]) -> Result<String> {
        let (code, out) = self.guest_process(
            r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe",
            &[
                "-NoLogo".into(),
                "-NoProfile".into(),
                "-NonInteractive".into(),
                "-Command".into(),
                PAYLOAD.to_owned(),
            ],
            &input(serial, fields),
        )?;
        match code {
            0 if out.len() <= 900 * 1024 => String::from_utf8(out).map_err(|_| LIST),
            0 => Err(LIST),
            10 => Err(DISK),
            11 => Err(INVALID),
            12 => Err(STALE),
            13 => Err(directory::EXISTS),
            14 => Err("non_empty"),
            15 => Err("file_busy"),
            _ => Err(AGENT),
        }
    }
    fn change_volume(&self, serial: Uuid, fields: [&str; 5]) -> Result<Reply> {
        if self.volume_command(serial, fields)?.trim() != "ok" {
            return Err(VERIFY);
        }
        Ok(Reply::Changed)
    }
    fn volume_letter(&self, serial: Uuid, fields: [&str; 5]) -> Result<String> {
        let volume = self.volume_command(serial, fields)?;
        let drive = volume.trim();
        if !drive::valid_drive(drive) {
            return Err(DISK);
        }
        Ok(drive.to_owned())
    }
    pub(super) fn drive(&self, serial: Uuid, op: DriveOp) -> Result<Reply> {
        let limit = self.drive_ready(serial)?;
        fn split(path: &str) -> (&str, &str) {
            path.rsplit_once('/').unwrap_or(("", path))
        }
        match op {
            DriveOp::List { folder } => {
                let out = self.volume_command(serial, ["list", &folder, "", "", ""])?;
                Ok(Reply::Directory(listing(&out, &folder)?))
            }
            DriveOp::CreateFolder { path } => {
                let (folder, leaf) = split(&path);
                self.change_volume(serial, ["mkdir", folder, leaf, "", ""])
            }
            DriveOp::Rename { path, name, stamp } => {
                let (folder, leaf) = split(&path);
                self.change_volume(serial, ["rename", folder, leaf, &stamp, &name])
            }
            DriveOp::Delete { path, stamp } => {
                let (folder, leaf) = split(&path);
                self.change_volume(serial, ["delete", folder, leaf, &stamp, ""])
            }
            DriveOp::Download { path, stamp } => {
                let (folder, leaf) = split(&path);
                let fields = ["read", folder, leaf, &stamp, ""];
                let drive = self.volume_letter(serial, fields)?;
                let wire = self.wire_leaf(&path.replace('/', r"\"))?;
                let reply = self.transmit(&format!(r"{drive}\{wire}"), limit)?;
                // Do not confirm a stream whose file was replaced mid-read.
                if self.volume_letter(serial, fields)? != drive {
                    return Err(STALE);
                }
                Ok(reply)
            }
        }
    }
    pub(super) fn drive_upload(
        &self,
        serial: Uuid,
        folder: &str,
        upload: Upload,
        reader: &mut impl Read,
    ) -> Result<Reply> {
        let limit = self.drive_ready(serial)?;
        let Upload { name, bytes } = upload;
        if !drive::valid_folder(folder)
            || !drive::valid_leaf(&name)
            || bytes > limit
            || (!folder.is_empty() && !drive::valid_path(&format!("{folder}/{name}")))
        {
            return Err(INVALID);
        }
        let stage = format!(".gh-{}.tmp", Uuid::new_v4().simple());
        let drive = self.volume_letter(serial, ["prepare", folder, &name, "", &stage])?;
        let result = self
            .write_file(reader, &format!(r"{drive}\{stage}"), bytes)
            .and_then(|sha256| {
                self.change_volume(serial, ["finish", folder, &name, "", &stage])?;
                Ok(Reply::Uploaded {
                    name,
                    bytes,
                    sha256,
                })
            });
        if result.is_err() {
            self.change_volume(serial, ["clean", "", "", "", &stage])?;
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn guest_rows_are_complete_and_sorted() {
        let raw = "GH1|K:|1000|900\r\nf|100-101-33|YQ==\r\nd|103-104-0|Yg==\r\nend\r\n";
        let v = listing(raw, "").unwrap();
        assert_eq!(v.entries[1].bytes, 33);
        assert_eq!(v.entries[0].name, "b");
        assert!(listing(&raw.replace("end", ""), "").is_err());
        assert!(listing(&raw.replace("K:", "../"), "").is_err());
        assert!(listing(&raw.replace("1000", "80"), "").is_err());
        assert!(listing(&raw.replace("Yg==", "YQ=="), "").is_err());
        assert_eq!(
            listing(&raw.replace("Yg==", "Li4="), "").unwrap().omitted,
            1
        );
    }
    #[test]
    fn guest_operation_is_constant_and_input_is_data() {
        let name = "报告 & $name %.zip";
        let payload =
            String::from_utf8(input(Uuid::from_u128(7), ["prepare", "", name, "", ""])).unwrap();
        assert_eq!(payload.lines().count(), 6);
        assert_eq!(payload.lines().next(), Some("Nw=="));
        assert!(!payload.contains(name));
        assert!(PAYLOAD.len() < 16000);
    }
}
