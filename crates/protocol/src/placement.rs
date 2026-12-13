//! Soft, short-lived scheduling hints shared by node samplers and Pod builders.
//! Cache entries influence ordering only. Runtime authority still requires the
//! complete pinned digest, node identity and placement constraints.
pub const CACHE_PREFIX: &str = "goldenhoop.dev.node-restriction.kubernetes.io/image-";

/// Construct a Kubernetes label key for a digest reported by the node.
/// Use 56 hexadecimal characters to fit the 63 byte label name limit.
pub fn image_cache_key(reference: &str) -> Option<String> {
    let (name, digest) = reference.rsplit_once("@sha256:")?;
    if name.is_empty()
        || digest.len() != 64
        || !digest
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return None;
    }
    Some(format!("{CACHE_PREFIX}{}", &digest[..56]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_cache_hints_require_pinned_digests() {
        let valid = format!("repo/x@sha256:{}", "ef".repeat(32));
        assert_eq!(
            image_cache_key(&valid),
            Some(format!("{CACHE_PREFIX}{}", "ef".repeat(28)))
        );
        assert!(image_cache_key("repo/x:latest").is_none());
        assert!(image_cache_key("x@sha256:1234").is_none());
    }
}
