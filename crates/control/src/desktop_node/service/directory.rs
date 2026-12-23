//! Enumerate one public desktop and publish one verified file at a time.
//! All command arguments are constants or private UUIDs. Customer file
//! names, contents, VM paths and options never enter the command parser.
use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use std::time::{Duration, Instant};

const PUBLIC: &str = r"C:\Users\Public\Desktop";
const LIST: &str = "listing";
const FILENAME: &str = "filename";
pub(super) const EXISTS: &str = "exists";

#[derive(Clone, Copy)]
enum Location {
    Desktop,
    Staging(Uuid),
}
impl Location {
    fn path(self) -> String {
        match self {
            Self::Desktop => PUBLIC.to_owned(),
            Self::Staging(id) => format!(r"{PUBLIC}\.gh-{}", id.simple()),
        }
    }
}

// There is no public RPC for executing a program or supplying an argument.
// Win7 has no reliable PowerShell runtime. cmd /U supplies audited UTF-16
// directory entries and MOVE /-Y accepts a negative answer for conflicts.
enum Op {
    List(Location),
    Make(Uuid),
    RemoveEmpty(Uuid),
    Move(Uuid),
    Clean(Uuid),
}
impl Op {
    fn args(&self) -> Vec<String> {
        let mut v = vec!["/D".into(), "/U".into(), "/V:OFF".into(), "/C".into()];
        match *self {
            Self::List(dir) => v.extend(["dir".into(), "/B".into(), "/A:-D-L".into(), dir.path()]),
            Self::Make(id) => v.extend(["mkdir".into(), Location::Staging(id).path()]),
            Self::RemoveEmpty(id) => v.extend(["rmdir".into(), Location::Staging(id).path()]),
            Self::Move(id) => v.extend([
                "move".into(),
                "/-Y".into(),
                format!(r"{}\*", Location::Staging(id).path()),
                format!(r"{PUBLIC}\"),
            ]),
            Self::Clean(id) => v.extend([
                "del".into(),
                "/Q".into(),
                format!(r"{}\*", Location::Staging(id).path()),
            ]),
        }
        v
    }
}

fn names(data: &[u8]) -> Result<Vec<String>> {
    let (pairs, tail) = data.as_chunks::<2>();
    if !tail.is_empty() || data.len() > 768 * 1024 {
        return Err(LIST);
    }
    let wide: Vec<_> = pairs.iter().copied().map(u16::from_le_bytes).collect();
    let text = String::from_utf16(&wide).map_err(|_| LIST)?;
    let mut list: Vec<_> = text
        .lines()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();
    list.sort_by_cached_key(|s| s.to_lowercase());
    Ok(list)
}

impl Machine {
    fn fixed(&self, op: Op) -> Result<(i64, Vec<u8>)> {
        self.guest_process(r"C:\Windows\System32\cmd.exe", &op.args(), b"N\r\n")
    }
    pub(super) fn guest_process(
        &self,
        program: &'static str,
        args: &[String],
        stdin: &[u8],
    ) -> Result<(i64, Vec<u8>)> {
        let pid = self.guest(
            "guest-exec",
            Some(json!({
                "path":program,"arg":args,
                "capture-output":true,"input-data":STANDARD.encode(stdin)
            })),
        )?["pid"]
            .as_u64()
            .ok_or(AGENT)?;
        let start = Instant::now();
        loop {
            let reply = self.guest("guest-exec-status", Some(json!({"pid":pid})))?;
            if reply["exited"] == true {
                if reply["out-truncated"] == true || reply["err-truncated"] == true {
                    return Err(LIST);
                }
                let bytes = STANDARD
                    .decode(reply["out-data"].as_str().unwrap_or_default())
                    .map_err(|_| LIST)?;
                return Ok((reply["exitcode"].as_i64().ok_or(AGENT)?, bytes));
            }
            if start.elapsed() >= Duration::from_secs(20) {
                return Err(AGENT);
            }
            std::thread::sleep(Duration::from_millis(90));
        }
    }
    fn entries(&self, dir: Location) -> Result<Vec<String>> {
        let (code, bytes) = self.fixed(Op::List(dir))?;
        match code {
            0 => names(&bytes),
            1 if bytes.is_empty() => Ok(vec![]),
            _ => Err(LIST),
        }
    }
    pub(super) fn list_files(&self) -> Result<Reply> {
        if !self.supports_files() {
            return Err(AGENT);
        }
        let mut names = self.entries(Location::Desktop)?;
        names.retain(|name| export_name(name));
        if serde_json::to_vec(&names).map_err(|_| LIST)?.len() > 1000 * 1024 {
            return Err(LIST);
        }
        Ok(Reply::Files { names })
    }
    fn with_stage<T>(&self, run: impl FnOnce(Uuid) -> Result<T>) -> Result<T> {
        let id = Uuid::new_v4();
        if self.fixed(Op::Make(id))?.0 != 0 {
            return Err(AGENT);
        }
        let result = run(id);
        // Never remove an existing destination, or recurse into directories.
        // A failed MOVE can exit zero. Success also requires an empty stage.
        if self.fixed(Op::RemoveEmpty(id))?.0 != 0 {
            if self.entries(Location::Staging(id))?.len() == 1 {
                let _ = self.fixed(Op::Clean(id));
                let _ = self.fixed(Op::RemoveEmpty(id));
            }
            return Err(result.err().unwrap_or(EXISTS));
        }
        result
    }
    // Older QGA builds collapse doubled percent signs during file-open.
    // Probe the actual guest using a fixed disposable leaf, never by trying
    // alternative spellings against an existing user file.
    pub(super) fn wire_leaf(&self, name: &str) -> Result<String> {
        if !name.contains('%') {
            return Ok(name.to_owned());
        }
        let doubled = self.with_stage(|id| {
            let dir = Location::Staging(id);
            let path = format!(r"{}\check%%.tmp", dir.path());
            let fd = self
                .guest("guest-file-open", Some(json!({"path":path,"mode":"w+b"})))?
                .as_u64()
                .ok_or(AGENT)?;
            self.guest("guest-file-close", Some(json!({"handle":fd})))?;
            let seen = self.entries(dir)?;
            if seen.len() != 1 || self.fixed(Op::Clean(id))?.0 != 0 {
                return Err(FILENAME);
            }
            match seen[0].as_str() {
                "check%%.tmp" => Ok(false),
                "check%.tmp" => Ok(true),
                _ => Err(FILENAME),
            }
        })?;
        Ok(if doubled {
            name.replace('%', "%%")
        } else {
            name.to_owned()
        })
    }
    pub(super) fn publish(
        &self,
        name: &str,
        write: impl FnOnce(&str) -> Result<String>,
    ) -> Result<String> {
        let wire = self.wire_leaf(name)?;
        if self
            .entries(Location::Desktop)?
            .iter()
            .any(|f| f.to_uppercase() == name.to_uppercase())
        {
            return Err(EXISTS);
        }
        let digest = self.with_stage(|id| {
            let dir = Location::Staging(id);
            let path = format!(r"{}\{wire}", dir.path());
            let hash = write(&path)?;
            if self.entries(dir)? != [name] {
                return Err(FILENAME);
            }
            if self.fixed(Op::Move(id))?.0 != 0 {
                return Err(EXISTS);
            }
            Ok(hash)
        })?;
        if !self.entries(Location::Desktop)?.iter().any(|f| f == name) {
            return Err(VERIFY);
        }
        Ok(digest)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn directory_supports_unicode_and_requires_whole_code_units() {
        let data: Vec<u8> = "开发 50% & (结果).docx\r\n测试🌈.zip\r\n"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(
            names(&data).unwrap(),
            ["开发 50% & (结果).docx", "测试🌈.zip"]
        );
        assert!(names(&data[..data.len() - 1]).is_err());
        assert!(names(&[0, 216]).is_err());
    }
    #[test]
    fn publication_uses_a_generated_directory_and_never_overwrites() {
        let id = Uuid::new_v4();
        let a = Op::Move(id).args();
        assert!(a.iter().any(|v| v == "/-Y"));
        assert_eq!(a[6], format!(r"{PUBLIC}\.gh-{}\*", id.simple()));
        assert_eq!(a[7], format!(r"{PUBLIC}\"));
    }
}
