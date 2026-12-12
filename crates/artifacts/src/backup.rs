//! Copy the exact object namespace of an installation into an offline backup.
use super::*;
use std::collections::BTreeMap;
use tokio::io::AsyncWriteExt;

impl BlobStore {
    async fn backup_inventory(
        &self,
    ) -> Result<BTreeMap<String, object_store::ObjectMeta>, ApiError> {
        let root = format!("goldenhoop/{}/", self.installation);
        let prefix = Path::from(root.trim_end_matches('/'));
        let mut list = self.backend.list(Some(&prefix));
        let mut objects = BTreeMap::new();
        while let Some(next) = list.next().await {
            let item = next.map_err(|_| unavailable())?;
            let key = item
                .location
                .as_ref()
                .strip_prefix(&root)
                .ok_or_else(unavailable)?;
            if key.split('/').any(|part| {
                part.is_empty()
                    || part == "."
                    || part == ".."
                    || !part
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_'))
            }) || objects.insert(key.to_owned(), item).is_some()
            {
                return Err(invalid("invalid or duplicate backup object"));
            }
        }
        Ok(objects)
    }

    /// Export a quiesced S3 namespace to a new directory under a private
    /// operator-owned staging area. Reject changing or ambiguous objects.
    /// The caller owns cleanup of the stage on any failure.
    pub async fn export_offline(&self, directory: &FsPath) -> Result<usize, ApiError> {
        if self.probe_scope || self.local_root.is_some() {
            return Err(invalid("offline export requires the installation S3 store"));
        }
        tokio::fs::create_dir(directory)
            .await
            .map_err(|_| unavailable())?;
        let before = self.backup_inventory().await?;
        for (key, meta) in &before {
            // S3 LIST may give sub-second timestamps, while GET only has an
            // HTTP date. Bind the read to the object generation via If-Match.
            let etag = meta
                .e_tag
                .clone()
                .filter(|v| !v.is_empty())
                .ok_or_else(unavailable)?;
            let options = object_store::GetOptions::new().with_if_match(Some(etag));
            let response = self
                .backend
                .get_opts(&meta.location, options)
                .await
                .map_err(backend)?;
            if response.meta.size != meta.size
                || response.meta.location != meta.location
                || response.meta.e_tag.as_deref().map(|v| v.trim_matches('"'))
                    != meta.e_tag.as_deref().map(|v| v.trim_matches('"'))
            {
                return Err(corrupt());
            }
            let dest = directory.join(key);
            tokio::fs::create_dir_all(dest.parent().ok_or_else(unavailable)?)
                .await
                .map_err(|_| unavailable())?;
            let mut out = tokio::fs::File::create_new(dest)
                .await
                .map_err(|_| unavailable())?;
            let mut bytes = response.into_stream();
            let mut written = 0_u64;
            while let Some(block) = bytes.next().await {
                let block = block.map_err(|_| unavailable())?;
                out.write_all(&block).await.map_err(|_| unavailable())?;
                written += block.len() as u64;
            }
            out.sync_all().await.map_err(|_| unavailable())?;
            if written != meta.size {
                return Err(unavailable());
            }
        }
        if before != self.backup_inventory().await? {
            return Err(unavailable());
        }
        Ok(before.len())
    }
}
