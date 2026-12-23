//! System volumes belong to the recovery set. Reconstruct them only into a
//! private stage, never into a bound PVC. A mounted source path and a live
//! volume's UID are different things; pin the reviewed raw digest as well.
use super::*;
use std::collections::BTreeSet;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Volume {
    pub source: PathBuf,
    pub claim_uid: Uuid,
    pub sha256: String,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Receipt {
    claim_uid: Uuid,
    sha256: String,
    bytes: u64,
    archive_id: String,
}

pub(super) fn capture(
    disks: &BTreeMap<Uuid, Volume>,
    repository: &Path,
    root: &Path,
) -> CliResult<BTreeMap<Uuid, Receipt>> {
    let mut result = BTreeMap::new();
    if disks.is_empty() {
        return Ok(result);
    }
    let blocks = root.join("disk-blocks");
    fs::create_dir(&blocks)?;
    let mut paths = BTreeSet::new();
    let mut claims = BTreeSet::new();
    for (&id, disk) in disks {
        let src = &disk.source;
        if !src.is_absolute()
            || src.canonicalize()? != *src
            || src.starts_with(repository.canonicalize()?)
            || !files::valid_id(&disk.sha256)
            || !paths.insert(src)
            || !claims.insert(disk.claim_uid)
            || disk.claim_uid.is_nil()
            || id.is_nil()
        {
            return Err(
                "use distinct offline volume paths, immutable IDs and reviewed raw digests".into(),
            );
        }
        let data = archive::pack(&blocks, src)?;
        let receipt = Receipt {
            claim_uid: disk.claim_uid,
            sha256: disk.sha256.clone(),
            archive_id: data["archive_id"]
                .as_str()
                .ok_or("missing archive ID")?
                .to_owned(),
            bytes: data["bytes"].as_u64().ok_or("missing archive length")?,
        };
        if data["sha256"] != disk.sha256 || receipt.bytes == 0 || !receipt.bytes.is_multiple_of(512)
        {
            return Err("source differs from the approved raw volume".into());
        }
        result.insert(id, receipt);
    }
    Ok(result)
}

pub(super) fn compare(
    plan: &BTreeMap<Uuid, Volume>,
    stored: &BTreeMap<Uuid, Receipt>,
) -> CliResult<()> {
    if plan.len() != stored.len()
        || plan.iter().any(|(id, d)| {
            stored.get(id).is_none_or(|r| {
                r.claim_uid != d.claim_uid
                    || d.sha256 != r.sha256
                    || !files::valid_id(&r.archive_id)
                    || !files::valid_id(&r.sha256)
                    || r.bytes == 0
                    || !r.bytes.is_multiple_of(512)
            })
        })
    {
        return Err("system disk coverage, claim identity or expected digest differs from the recovery plan".into());
    }
    Ok(())
}

pub(super) fn materialize(disks: &BTreeMap<Uuid, Receipt>, stage: &Path) -> CliResult<()> {
    if disks.is_empty() {
        return Ok(());
    }
    let target = stage.join("system-disks");
    fs::create_dir(&target)?;
    for (id, disk) in disks {
        let folder = target.join(id.to_string());
        fs::create_dir(&folder)?;
        let data = archive::restore(
            &stage.join("payload/disk-blocks"),
            &disk.archive_id,
            &folder.join("disk.img"),
            None,
        )?;
        if data["sha256"] != disk.sha256 || data["bytes"] != disk.bytes {
            return Err("restored volume differs from manifest".into());
        }
        #[cfg(unix)]
        fs::File::open(folder)?.sync_all()?;
    }
    #[cfg(unix)]
    fs::File::open(target)?.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_metadata_only_backup_is_rejected_when_a_system_volume_is_expected() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let stage = base.join("stage");
        let repo = base.join("repository");
        let src = base.join("source.raw");
        fs::create_dir(&repo).unwrap();
        fs::create_dir_all(stage.join("payload")).unwrap();
        fs::write(&src, vec![67u8; 8192]).unwrap();
        let id = Uuid::new_v4();
        let disks = BTreeMap::from([(
            id,
            Volume {
                source: src.clone(),
                claim_uid: Uuid::new_v4(),
                sha256: files::digest(&src).unwrap(),
            },
        )]);
        assert!(compare(&disks, &BTreeMap::new()).is_err());
        let mut captured = capture(&disks, &repo, &stage.join("payload")).unwrap();
        compare(&disks, &captured).unwrap();
        fs::remove_file(src).unwrap();
        materialize(&captured, &stage).unwrap();
        assert_eq!(
            files::digest(&stage.join(format!("system-disks/{id}/disk.img"))).unwrap(),
            disks[&id].sha256
        );
        captured.get_mut(&id).unwrap().claim_uid = Uuid::new_v4();
        assert!(compare(&disks, &captured).is_err());
        assert!(materialize(&captured, &stage).is_err());
    }
}
