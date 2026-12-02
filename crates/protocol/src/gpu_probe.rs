use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::MAX_SANDBOX_GPUS;

/// Wire protocol version understood by the guest probe and its verifier.
pub const NVIDIA_PROBE_PROTOCOL: u8 = 1;
/// Maximum output size in bytes allowed for the NVIDIA probe command.
pub const NVIDIA_PROBE_OUTPUT_BYTES: u64 = 4096;
/// Absolute path of the trusted probe executable inside the guest.
pub const NVIDIA_PROBE_BINARY: &str = "/usr/local/libexec/goldenhoop-nvidia-probe";

/// Private output from the digest-pinned guest probe. A valid shape alone
/// does not establish availability; only the trusted, original execution can.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct NvidiaProbeReceipt {
    /// Probe wire format version; must match [`NVIDIA_PROBE_PROTOCOL`].
    pub protocol: u8,
    /// Fresh non-nil challenge supplied for this execution.
    pub challenge: Uuid,
    /// Per-device results in the probe's enumeration order.
    pub devices: Vec<NvidiaProbeDevice>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct NvidiaProbeDevice {
    /// Non-nil NVIDIA device UUID; each device may occur only once.
    pub id: Uuid,
    /// Value computed from the challenge and this device's ordinal.
    pub result: u32,
}

/// Derive a per-device input from the execution challenge and zero-based ordinal.
pub fn nvidia_probe_input(challenge: Uuid, ordinal: u32) -> u32 {
    let seed = challenge.as_u128();
    let state = [96, 64, 32, 0].into_iter().fold(0_u32, |acc, offset| {
        acc.rotate_left(7) ^ (seed >> offset) as u32
    });
    state.wrapping_add(ordinal.wrapping_mul(0x9e37_79b9))
}

/// Compute the expected arithmetic response for a device's challenge input.
pub fn nvidia_probe_result(input: u32) -> u32 {
    input.wrapping_mul(1_664_525).wrapping_add(1_013_904_223)
}

impl NvidiaProbeReceipt {
    /// Check the protocol, challenge, exact count, unique device IDs and expected results. A
    /// zero count accepts only an empty list. Trust also depends on the provenance of the
    /// execution.
    pub fn verifies(&self, challenge: Uuid, count: u32) -> bool {
        if self.protocol != NVIDIA_PROBE_PROTOCOL
            || self.challenge != challenge
            || challenge.is_nil()
            || count > MAX_SANDBOX_GPUS
            || self.devices.len() != count as usize
        {
            return false;
        }
        let mut unique = BTreeSet::new();
        self.devices.iter().enumerate().all(|(ordinal, device)| {
            !device.id.is_nil()
                && unique.insert(device.id)
                && device.result
                    == nvidia_probe_result(nvidia_probe_input(challenge, ordinal as u32))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_receipt_cannot_cross_probe_or_device_identity() {
        let challenge = Uuid::from_u128(0x01020304_05060708_090a0b0c_0d0e0f10);
        let mut receipt = NvidiaProbeReceipt {
            protocol: NVIDIA_PROBE_PROTOCOL,
            challenge,
            devices: vec![],
        };
        assert!(receipt.verifies(challenge, 0));
        assert!(!receipt.verifies(challenge, 1));
        receipt.devices = vec![
            NvidiaProbeDevice {
                id: Uuid::from_u128(1),
                result: 1479662192,
            },
            NvidiaProbeDevice {
                id: Uuid::from_u128(2),
                result: 1586740949,
            },
        ];
        assert!(receipt.verifies(challenge, 2));
        assert!(!receipt.verifies(Uuid::from_u128(7), 2));
        assert!(!receipt.verifies(challenge, 0));
        receipt.devices[0].id = receipt.devices[1].id;
        assert!(!receipt.verifies(challenge, 2));
    }
}
