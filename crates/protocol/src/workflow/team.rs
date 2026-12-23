//! Project management extensions. A project identifier is never inferred from the
//! current browser page, an account label or a sandbox name.
use crate::LaunchSandbox;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MemberRole {
    Maintainer,
    Editor,
    Tester,
    Reader,
}
impl MemberRole {
    pub fn name(self) -> &'static str {
        match self {
            Self::Maintainer => "maintainer",
            Self::Editor => "editor",
            Self::Tester => "tester",
            Self::Reader => "reader",
        }
    }
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Abilities {
    pub share_files: bool,
    pub publish_templates: bool,
    pub process_tests: bool,
}
impl Abilities {
    pub fn defaults(role: &str) -> Self {
        Self {
            share_files: matches!(role, "owner" | "maintainer"),
            publish_templates: matches!(role, "owner" | "maintainer"),
            process_tests: matches!(role, "owner" | "maintainer" | "tester" | "editor"),
        }
    }
}
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ImageVersion {
    pub id: Uuid,
    pub sha256: String,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct GrantPatch {
    pub subject: String,
    pub use_image: Option<bool>,
    pub snapshot: Option<bool>,
    pub maintain: Option<bool>,
    pub delegate: Option<bool>,
    pub deny: Option<bool>,
    pub expires: Option<i64>,
    #[serde(default)]
    pub clear_expiry: bool,
}
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Revision {
    pub revision: i64,
    pub change: Change,
}
#[derive(Clone, Deserialize, Serialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Change {
    Rename {
        name: String,
    },
    UpdatePolicy {
        run_quota: Option<i64>,
        external_sharing: bool,
    },
    Transfer {
        member: Uuid,
    },
    Archive {
        impact: String,
    },
    Restore,
    Trash {
        impact: String,
    },
    Leave,
    Detach {
        workspace: Uuid,
    },
    Member {
        member: Uuid,
        role: Option<MemberRole>,
    },
    Group {
        group: Option<Uuid>,
        label: String,
        members: BTreeSet<Uuid>,
    },
    RemoveGroup {
        group: Uuid,
    },
    RolePolicy {
        role: MemberRole,
        rights: Abilities,
    },
    LinkImages {
        images: Vec<ImageVersion>,
        confirmed_clean_sha256: BTreeSet<String>,
        ceiling: u8,
    },
    ImageDefaults {
        image: Uuid,
        cpu_millis: Option<u32>,
        memory_mib: Option<u64>,
    },
    UnlinkImage {
        image: Uuid,
    },
    Authorize {
        images: Vec<ImageVersion>,
        patches: Vec<GrantPatch>,
    },
    Template {
        template: Option<Uuid>,
        expected_version: i64,
        title: String,
        definition: Box<LaunchSandbox>,
        #[serde(default)]
        publish: bool,
    },
    ReviewTemplate {
        template: Uuid,
        version: i64,
        approve: bool,
    },
    RetireTemplate {
        template: Uuid,
    },
    Request {
        purpose: String,
        object: Uuid,
    },
    ResolveRequest {
        request: Uuid,
        approve: bool,
    },
    Assign {
        run: Uuid,
        assignee: Uuid,
        expected_revision: i64,
    },
    Claim {
        run: Uuid,
        expected_revision: i64,
    },
    Share {
        kind: String,
        object: Uuid,
        version: i64,
        recipient: Uuid,
        hours: u32,
    },
    Revoke {
        share: Uuid,
    },
    Retention {
        days: i64,
    },
}
