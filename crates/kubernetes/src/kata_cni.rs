use std::net::Ipv4Addr;

use serde_json::{Value, json};
use thiserror::Error;

pub const KATA_DETACHED_CNI_DIR: &str = "/etc/cni/goldenhoop-kata-detached";
const CNI_NAME: &str = "goldenhoop-kata-detached";
const IPAM_DATA_DIR: &str = "/var/lib/cni/goldenhoop-kata-detached";

#[derive(Debug, Error)]
#[error(
    "expected a canonical node-local IPv4 /16 through /29 subnet in private or benchmarking space"
)]
pub struct KataDetachedSubnet;

/// Render the only CNI chain for the disconnected Kata runtime. Install this
/// on the trusted node before enabling its runtime handler. The caller owns
/// the allocation of a disjoint subnet for that node.
pub fn kata_detached_cni(subnet: &str) -> Result<Value, KataDetachedSubnet> {
    let (address, length) = subnet.split_once('/').ok_or(KataDetachedSubnet)?;
    let ip: Ipv4Addr = address.parse().map_err(|_| KataDetachedSubnet)?;
    let length: u8 = length.parse().map_err(|_| KataDetachedSubnet)?;
    if !(16..=29).contains(&length) || format!("{ip}/{length}") != subnet {
        return Err(KataDetachedSubnet);
    }
    let ip = u32::from(ip);
    let host_bits = u32::MAX >> length;
    let first = private_block(Ipv4Addr::from(ip));
    if ip & host_bits != 0
        || first.is_none()
        || first != private_block(Ipv4Addr::from(ip | host_bits))
    {
        return Err(KataDetachedSubnet);
    }

    Ok(json!({
        "cniVersion": "1.0.0",
        "name": CNI_NAME,
        "plugins": [{
            "type": "dummy",
            "ipam": {"type": "host-local", "subnet": subnet, "dataDir": IPAM_DATA_DIR},
        }],
    }))
}

fn private_block(address: Ipv4Addr) -> Option<u8> {
    match address.octets() {
        [10, ..] => Some(1),
        [172, 16..=31, ..] => Some(2),
        [192, 168, ..] => Some(3),
        [198, 18..=19, ..] => Some(4),
        _ => None,
    }
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
pub(crate) fn lease_path(ip: Ipv4Addr) -> Option<std::path::PathBuf> {
    private_block(ip).map(|_| {
        std::path::Path::new(IPAM_DATA_DIR)
            .join(CNI_NAME)
            .join(ip.to_string())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detached_cni_refuses_non_local_or_noncanonical_address_pools() {
        for subnet in [
            "8.8.8.0/24",
            "127.0.0.0/24",
            "10.7.0.1/24",
            "198.20.0.0/24",
            "10.7.0.0/30",
            "10.7.0.0/024",
            "fd00::/64",
        ] {
            assert!(kata_detached_cni(subnet).is_err(), "{subnet}");
        }
        assert!(kata_detached_cni("10.7.0.0/16").is_ok());
        assert!(kata_detached_cni("198.18.13.0/24").is_ok());
    }
}
