//! Binary HTTP transfer helpers. The JSON helpers remain available for older agents.
use super::*;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

const DIGEST: &str = "x-content-sha256";

impl Client {
    fn upload_route(
        &self,
        id: Uuid,
        path: &str,
        bytes: &[u8],
        upload_id: Uuid,
    ) -> Result<(Url, String)> {
        if upload_id.is_nil() || bytes.len() as u64 > WORKSPACE_FILE_LIMIT {
            return Err(Error::Protocol("invalid upload ID or workspace file size"));
        }
        let digest = format!("{:x}", Sha256::digest(bytes));
        let mut url = self.url(&format!("v1/sandboxes/{id}/files/upload"))?;
        url.query_pairs_mut()
            .append_pair("path", path)
            .append_pair("upload_id", &upload_id.to_string())
            .append_pair("size", &bytes.len().to_string())
            .append_pair("sha256", &digest);
        Ok((url, digest))
    }

    /// Retry a disconnected upload with the same UUID, path and bytes. The agent
    /// retains progress for 60 seconds of inactivity. A successful return means
    /// the complete file was committed and its SHA-256 verified.
    pub async fn upload_resumable(
        &self,
        id: Uuid,
        path: &str,
        bytes: &[u8],
        upload_id: Uuid,
    ) -> Result<String> {
        let (url, digest) = self.upload_route(id, path, bytes, upload_id)?;
        let mut offset = 0;
        let mut hash = Sha256::new();
        let mut probing = true;
        loop {
            let mut part = url.clone();
            let end = if probing {
                0
            } else {
                (offset + FILE_CHUNK_BYTES).min(bytes.len())
            };
            if !probing {
                part.query_pairs_mut()
                    .append_pair("offset", &offset.to_string())
                    .append_pair("prefix_sha256", &format!("{:x}", hash.clone().finalize()));
            }
            let response = Self::checked(
                self.0
                    .http
                    .put(part)
                    .header("content-type", "application/octet-stream")
                    .body(bytes[offset..end].to_vec())
                    .timeout(Duration::from_secs(30))
                    .send()
                    .await
                    .map_err(|_| Error::Transport)?,
            )
            .await?;
            let progress: UploadProgress =
                serde_json::from_slice(&Self::body(response, 4096).await?)
                    .map_err(|_| Error::Protocol("invalid upload progress"))?;
            if progress.upload_id != upload_id
                || progress.offset > bytes.len() as u64
                || (!probing && progress.offset != end as u64)
            {
                return Err(Error::Protocol("unexpected upload identity or cursor"));
            }
            let next = progress.offset as usize;
            hash.update(&bytes[offset..next]);
            if progress.prefix_sha256 != format!("{:x}", hash.clone().finalize())
                || progress.complete != (next == bytes.len())
            {
                return Err(Error::Protocol("upload prefix or completion mismatch"));
            }
            if progress.complete {
                return Ok(digest);
            }
            offset = next;
            probing = false;
        }
    }

    /// Discard pending staging for the same upload identity. A committed file stays available.
    pub async fn cancel_upload(
        &self,
        id: Uuid,
        path: &str,
        bytes: &[u8],
        upload_id: Uuid,
    ) -> Result<()> {
        let (url, _) = self.upload_route(id, path, bytes, upload_id)?;
        let response = Self::checked(
            self.0
                .http
                .delete(url)
                .timeout(Duration::from_secs(30))
                .send()
                .await
                .map_err(|_| Error::Transport)?,
        )
        .await?;
        if response.status() != reqwest::StatusCode::NO_CONTENT {
            return Err(Error::Protocol("unexpected upload cancellation reply"));
        }
        Ok(())
    }

    /// Stream a reader into an atomic workspace replacement, returning the verified SHA-256.
    /// An interrupted upload is never automatically retried. After a lost response,
    /// check the destination before deciding whether to send the file again.
    pub async fn upload_file<R>(&self, id: Uuid, path: &str, mut source: R) -> Result<String>
    where
        R: AsyncRead + Unpin + Send + 'static,
    {
        let url = self.url(&format!("v1/sandboxes/{id}/files/content"))?;
        let (digest_tx, mut digest_rx) = tokio::sync::oneshot::channel();
        let chunks = async_stream::stream! {
            let mut hash = Sha256::new();
            let mut transferred = 0_u64;
            let mut buf = vec![0_u8; 65_536];
            loop {
                match source.read(&mut buf).await {
                    Ok(0) => break,
                    Ok(n) => {
                        transferred += n as u64;
                        if transferred > WORKSPACE_FILE_LIMIT {
                            yield Err(std::io::Error::other("file exceeds upload limit"));
                            return;
                        }
                        hash.update(&buf[..n]);
                        yield Ok(buf[..n].to_vec());
                    }
                    Err(error) => {
                        yield Err(error);
                        return;
                    }
                }
            }
            let _ = digest_tx.send(format!("{:x}", hash.finalize()));
        };
        let response = Self::checked(
            self.0
                .http
                .put(url)
                .query(&[("path", path)])
                .header("content-type", "application/octet-stream")
                .timeout(Duration::from_secs(120))
                .body(reqwest::Body::wrap_stream(chunks))
                .send()
                .await
                .map_err(|_| Error::Transport)?,
        )
        .await?;
        let digest = digest_rx
            .try_recv()
            .map_err(|_| Error::Protocol("upload ended before EOF"))?;
        if response.status() != reqwest::StatusCode::NO_CONTENT
            || response.headers().get(DIGEST).and_then(|v| v.to_str().ok()) != Some(digest.as_str())
        {
            return Err(Error::Protocol("upload digest mismatch"));
        }
        Ok(digest)
    }

    /// Stream workspace bytes to a writer. Only a successful return confirms
    /// length and digest. Discard any partial output on error or cancellation.
    pub async fn download_file<W: AsyncWrite + Unpin>(
        &self,
        id: Uuid,
        path: &str,
        max: u64,
        destination: &mut W,
    ) -> Result<u64> {
        self.receive_file(id, path, max, None, destination).await
    }

    /// Append only the missing suffix to a writer already positioned after
    /// `prefix`. The supplied original SHA-256 must match the current file.
    /// On success the returned byte count includes the prefix. A failed check
    /// means the staging output must not be published.
    pub async fn resume_download<W: AsyncWrite + Unpin>(
        &self,
        id: Uuid,
        path: &str,
        max: u64,
        prefix: &[u8],
        sha256: &str,
        destination: &mut W,
    ) -> Result<u64> {
        if prefix.is_empty()
            || prefix.len() as u64 >= max
            || sha256.len() != 64
            || !sha256
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        {
            return Err(Error::Protocol("invalid resume prefix or SHA-256"));
        }
        self.receive_file(id, path, max, Some((prefix, sha256)), destination)
            .await
    }

    async fn receive_file<W: AsyncWrite + Unpin>(
        &self,
        id: Uuid,
        path: &str,
        max: u64,
        resume: Option<(&[u8], &str)>,
        destination: &mut W,
    ) -> Result<u64> {
        if !(1..=WORKSPACE_FILE_LIMIT).contains(&max) {
            return Err(Error::Protocol("invalid file download limit"));
        }
        let url = self.url(&format!("v1/sandboxes/{id}/files/content"))?;
        let mut request = self
            .0
            .http
            .get(url)
            .query(&[("path", path), ("max_bytes", &max.to_string())])
            .timeout(Duration::from_secs(120));
        let mut hash = Sha256::new();
        let mut written = 0_u64;
        let mut expected_status = reqwest::StatusCode::OK;
        if let Some((prefix, sha256)) = resume {
            written = prefix.len() as u64;
            hash.update(prefix);
            expected_status = reqwest::StatusCode::PARTIAL_CONTENT;
            request = request
                .header("range", format!("bytes={written}-"))
                .header("if-match", format!("\"{sha256}\""));
        }
        let response = Self::checked(request.send().await.map_err(|_| Error::Transport)?).await?;
        let length = response
            .content_length()
            .filter(|n| *n <= max - written)
            .ok_or(Error::Protocol("invalid download length"))?
            + written;
        let digest = response
            .headers()
            .get(DIGEST)
            .and_then(|v| v.to_str().ok())
            .ok_or(Error::Protocol("missing download digest"))?
            .to_owned();
        if let Some((_, original)) = resume {
            let range = format!("bytes {written}-{}/{length}", length - 1);
            if length == written
                || original != digest
                || response
                    .headers()
                    .get("content-range")
                    .and_then(|v| v.to_str().ok())
                    != Some(range.as_str())
            {
                return Err(Error::Protocol("download range or SHA-256 mismatch"));
            }
        }
        if response.status() != expected_status
            || response
                .headers()
                .get("content-type")
                .and_then(|v| v.to_str().ok())
                != Some("application/octet-stream")
        {
            return Err(Error::Protocol("invalid workspace file response"));
        }
        let mut bytes = response.bytes_stream();
        while let Some(chunk) = bytes.next().await {
            let chunk = chunk.map_err(|_| Error::Transport)?;
            written += chunk.len() as u64;
            if written > length {
                return Err(Error::Protocol("excess download bytes"));
            }
            hash.update(&chunk);
            destination
                .write_all(&chunk)
                .await
                .map_err(|_| Error::Transport)?;
        }
        if written != length || format!("{:x}", hash.finalize()) != digest {
            return Err(Error::Protocol("file length or digest mismatch"));
        }
        destination.flush().await.map_err(|_| Error::Transport)?;
        Ok(written)
    }
}
