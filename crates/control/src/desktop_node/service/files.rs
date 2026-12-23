//! Byte transfer and in-guest digest verification. Only a validated public
//! desktop leaf reaches the file API. Staging is internal to the node.
use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use sha2::{Digest, Sha256};

// Legacy Windows guest agents can stop responding to larger base64 frames.
// One libvirt connection amortizes the cost of smaller reads and writes.
const CHUNK: usize = 32 * 1024;
impl Machine {
    pub(super) fn export(&self, name: &str) -> Result<Reply> {
        let limit = env::var("GH_DESKTOP_UPLOAD_MIB")
            .ok()
            .and_then(|s| s.parse::<u32>().ok())
            .unwrap_or(0);
        if limit == 0 || !export_name(name) {
            return Err(INVALID);
        }
        if !self.supports_files() {
            return Err(AGENT);
        }
        let path = format!(r"C:\Users\Public\Desktop\{}", self.wire_leaf(name)?);
        self.transmit(&path, u64::from(limit) << 20)
    }
    pub(super) fn transmit(&self, path: &str, limit: u64) -> Result<Reply> {
        let handle = self
            .guest("guest-file-open", Some(json!({"path":path,"mode":"rb"})))?
            .as_u64()
            .ok_or(AGENT)?;
        let result = self.send_file(handle, limit);
        let closed = self.guest("guest-file-close", Some(json!({"handle":handle})));
        let sha256 = result?;
        closed?;
        Ok(Reply::Verified { sha256 })
    }
    fn send_file(&self, h: u64, limit: u64) -> Result<String> {
        let seek = |whence: u8| {
            self.guest(
                "guest-file-seek",
                Some(json!({"handle":h,"offset":0,"whence":whence})),
            )?["position"]
                .as_u64()
                .ok_or(VERIFY)
        };
        let size = seek(2)?;
        if size > limit || seek(0)? != 0 {
            return Err(CAPACITY);
        }
        respond(Reply::Sending { bytes: size }).map_err(|_| UNAVAILABLE)?;
        let mut left = size;
        let mut hash = Sha256::new();
        let mut out = io::stdout().lock();
        while left != 0 {
            let len = left.min(CHUNK as u64);
            let part = self.guest("guest-file-read", Some(json!({"handle":h,"count":len})))?;
            let data = STANDARD
                .decode(part["buf-b64"].as_str().ok_or(VERIFY)?)
                .map_err(|_| VERIFY)?;
            if data.len() as u64 != len || part["count"] != len {
                return Err(VERIFY);
            }
            hash.update(&data);
            out.write_all(&data).map_err(|_| UNAVAILABLE)?;
            left -= len;
        }
        out.flush().map_err(|_| UNAVAILABLE)?;
        if seek(2)? != size {
            return Err(VERIFY);
        }
        Ok(format!("{:x}", hash.finalize()))
    }
    pub(super) fn supports_files(&self) -> bool {
        let Ok(info) = self.guest("guest-info", None) else {
            return false;
        };
        info["supported_commands"].as_array().is_some_and(|list| {
            ["guest-exec", "guest-exec-status"].iter().all(|&name| {
                list.iter()
                    .any(|e| e["enabled"] == true && e["name"] == name)
            }) && ["open", "write", "flush", "seek", "read", "close"]
                .iter()
                .all(|name| {
                    list.iter()
                        .any(|e| e["enabled"] == true && e["name"] == format!("guest-file-{name}"))
                })
        })
    }
    pub(super) fn upload(&self, upload: Upload, reader: &mut impl Read) -> Result<Reply> {
        let limit = env::var("GH_DESKTOP_UPLOAD_MIB")
            .ok()
            .and_then(|s| s.parse::<u32>().ok())
            .unwrap_or(0);
        if limit == 0 || upload.bytes > (u64::from(limit) << 20) || !valid_file(&upload.name) {
            return Err(INVALID);
        }
        if !self.supports_files() {
            return Err(AGENT);
        }
        let name = upload.name;
        let sha256 = self.publish(&name, |path| self.write_file(reader, path, upload.bytes))?;
        Ok(Reply::Uploaded {
            name,
            bytes: upload.bytes,
            sha256,
        })
    }
    pub(super) fn write_file(
        &self,
        reader: &mut impl Read,
        path: &str,
        bytes: u64,
    ) -> Result<String> {
        let handle = self
            .guest("guest-file-open", Some(json!({"path":path,"mode":"w+b"})))?
            .as_u64()
            .ok_or(AGENT)?;
        let result = self.stream(reader, handle, bytes);
        self.guest("guest-file-close", Some(json!({"handle":handle})))?;
        result
    }
    fn stream(&self, reader: &mut impl Read, handle: u64, length: u64) -> Result<String> {
        respond(Reply::Receiving).map_err(|_| UNAVAILABLE)?;
        let mut hash = Sha256::new();
        let mut left = length;
        let mut data = vec![0; CHUNK];
        while left > 0 {
            let n = left.min(CHUNK as u64) as usize;
            reader.read_exact(&mut data[..n]).map_err(|_| VERIFY)?;
            let res = self.guest(
                "guest-file-write",
                Some(json!({"handle":handle,"buf-b64":STANDARD.encode(&data[..n])})),
            )?;
            if res["count"] != n {
                return Err(VERIFY);
            }
            hash.update(&data[..n]);
            left -= n as u64;
        }
        if reader.read(&mut data[..1]).map_err(|_| VERIFY)? != 0 {
            return Err(VERIFY);
        }
        self.guest("guest-file-flush", Some(json!({"handle":handle})))?;
        let seek = self.guest(
            "guest-file-seek",
            Some(json!({"handle":handle,"offset":0,"whence":0})),
        )?;
        if seek["position"] != 0 {
            return Err(VERIFY);
        }
        let mut check = Sha256::new();
        let mut left = length;
        while left > 0 {
            let n = left.min(CHUNK as u64) as usize;
            let v = self.guest("guest-file-read", Some(json!({"handle":handle,"count":n})))?;
            let actual = STANDARD
                .decode(v["buf-b64"].as_str().ok_or(VERIFY)?)
                .map_err(|_| VERIFY)?;
            if v["count"] != n || actual.len() != n {
                return Err(VERIFY);
            }
            check.update(&actual);
            left -= n as u64;
        }
        let digest = hash.finalize();
        if check.finalize() != digest {
            return Err(VERIFY);
        }
        Ok(format!("{digest:x}"))
    }
}
