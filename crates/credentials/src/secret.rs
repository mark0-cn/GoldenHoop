use serde::{Deserialize, Serialize};
use uuid::Uuid;
use zeroize::Zeroizing;

/// A plaintext credential held in a string that is zeroized on drop.
///
/// Each clone owns another plaintext copy. Serialization emits the actual value.
/// Send it only over the private control path and use [`CredentialBinding`]
/// for logs or readback. Deserialization accepts 1 byte through 32 KiB of UTF-8.
#[derive(Clone)]
pub struct Secret(pub Zeroizing<String>);
impl Serialize for Secret {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}
impl<'de> Deserialize<'de> for Secret {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Zeroizing::new(String::deserialize(deserializer)?);
        if value.is_empty() || value.len() > 32 * 1024 {
            return Err(serde::de::Error::custom("invalid credential value size"));
        }
        Ok(Self(value))
    }
}

/// How the trusted broker obtains the value for one credential binding.
#[derive(Clone, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum SecretSource {
    /// Use a private value supplied when writing the binding.
    Literal {
        /// Plaintext input, encrypted by the credential store for persistence.
        #[schema(value_type = String, write_only = true)]
        value: Secret,
    },
    /// Ask a registered operator-controlled resolver for a value at request time.
    Exchange {
        /// Lookup name in the operator's registry, not an endpoint URL.
        resolver: String,
    },
}

/// Private input for creating or rotating a binding with optimistic concurrency.
#[derive(Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct WriteCredential {
    /// Set to zero for creation or to the current binding revision for rotation.
    pub expected_revision: u64,
    pub binding: crate::BindingSpec,
    pub secret: SecretSource,
}

/// Control-plane observation of a binding's installation or revocation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CredentialState {
    /// The desired binding revision is awaiting confirmation.
    Pending,
    /// The controller confirmed installation. Compare applied and desired revisions.
    Active,
    /// Removal is requested and has not yet been confirmed.
    Revoking,
    /// Removal has been confirmed for this binding.
    Revoked,
    Failed,
}

/// Public credential metadata returned by the control plane, with no secret value.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct CredentialBinding {
    pub id: Uuid,
    pub sandbox_id: Uuid,
    /// Desired binding revision, incremented when the binding changes.
    pub revision: u64,
    /// Revision confirmed by the controller, if observed. The broker requires it to match `revision`.
    pub applied_revision: Option<u64>,
    pub state: CredentialState,
    pub binding: crate::BindingSpec,
}
