//! Project files and durable, multi-environment workflow requests. Object IDs
//! always refer to immutable bytes. A path is a presentation name, not a disk path.
use crate::WorkspaceNetwork;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use uuid::Uuid;
pub mod team;

/// The web console and SDKs hash bounded chunks independently. Only missing
/// chunks within the same authorization domain need to be transmitted.
pub const CHUNK_BYTES: usize = 4 * 1024 * 1024;

/// Optional companion to a LaunchSandbox request. The server verifies the
/// selected project before admission and queues delivery on this generation.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LaunchFiles {
    pub space: Uuid,
    #[serde(default)]
    pub inputs: Vec<Uuid>,
    #[serde(default)]
    pub collect: Vec<String>,
    #[serde(default)]
    pub snapshot: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    #[default]
    Reader,
    Editor,
    Owner,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum FileKind {
    #[default]
    File,
    Build,
    Result,
    Folder,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UploadSpec {
    pub path: String,
    pub size: u64,
    pub chunks: Vec<String>,
    #[serde(default)]
    pub sha256: Option<String>,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub commit: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub id: Uuid,
    pub space: Uuid,
    pub path: String,
    pub kind: FileKind,
    pub version: String,
    pub commit: String,
    pub actor: Uuid,
    pub source: Option<Uuid>,
    pub run: Option<Uuid>,
    pub size: u64,
    pub sha256: String,
    pub created_at: i64,
    pub expires_at: Option<i64>,
}

/// A destination is either an owned physical sandbox or a catalog template.
/// Automatic allocation never changes an existing sandbox's network or lifetime.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Target {
    Sandbox {
        sandbox_id: Uuid,
    },
    Template {
        environment: String,
        #[serde(default)]
        network: WorkspaceNetwork,
        #[serde(default)]
        desktop: bool,
        #[serde(default)]
        cpu_millis: Option<u32>,
        #[serde(default)]
        memory_mib: Option<u64>,
        #[serde(default)]
        allow_hosts: Vec<String>,
    },
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// Verify delivery and leave the existing or freshly created machine available.
    #[default]
    Deliver,
    /// Record the submitted human verdict. A connected viewer is not a pass.
    Manual,
    /// Verify that the files landed. This does not run an application.
    Verify,
    /// Only a runtime with managed command support may execute a command.
    Command,
    /// Keep a failed command open for an explicit human decision.
    Handoff,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Plan {
    pub name: String,
    pub targets: Vec<Target>,
    pub inputs: Vec<Uuid>,
    pub outputs: Vec<String>,
    pub mode: Mode,
    pub argv: Vec<String>,
    pub timeout_seconds: u64,
    pub destination: String,
    pub snapshot: bool,
    pub parallelism: Option<u32>,
    pub ttl_seconds: u64,
    pub release_success: bool,
    pub hold_failure_seconds: u64,
}
impl Default for Plan {
    fn default() -> Self {
        Self {
            name: String::new(),
            targets: vec![],
            inputs: vec![],
            outputs: vec![],
            mode: Mode::Deliver,
            argv: vec![],
            timeout_seconds: 300,
            destination: String::new(),
            snapshot: false,
            parallelism: None,
            ttl_seconds: 3600,
            release_success: true,
            hold_failure_seconds: 900,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    Pass,
    Fail,
    Cancel,
    Release,
    Restore,
    Retry,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    IntegrationIssue {
        plan_id: Uuid,
        name: String,
        hours: u32,
    },
    IntegrationRevoke {
        integration: Uuid,
    },
    StorageList {
        #[serde(default)]
        after: Option<Uuid>,
    },
    ProjectCreate {
        name: String,
    },
    ProjectUpdate {
        #[serde(default)]
        quota_mib: Option<u64>,
        #[serde(default)]
        retention_days: Option<u32>,
    },
    ProjectShare {
        #[serde(default)]
        email: Option<String>,
        #[serde(default)]
        key_id: Option<Uuid>,
        #[serde(default)]
        member: Option<Uuid>,
        role: Option<Role>,
    },
    ProjectLink {
        workspace: Uuid,
        sandbox_id: Option<Uuid>,
        #[serde(default)]
        collect: Vec<String>,
        #[serde(default)]
        detach: bool,
    },
    FolderCreate {
        path: String,
    },
    UploadStart {
        spec: UploadSpec,
    },
    UploadFinish {
        upload: Uuid,
    },
    /// Import only a selected file from an attached GH-Projects disk.
    /// The stamp is returned by the listing of the same running sandbox.
    DriveImport {
        sandbox_id: Uuid,
        path: String,
        stamp: String,
        save_as: String,
    },
    StorageImport {
        sandbox_id: Uuid,
        path: String,
        save_as: String,
        #[serde(default)]
        version: String,
        #[serde(default)]
        commit: String,
    },
    ArtifactPublish {
        file: Uuid,
        path: String,
        version: String,
        #[serde(default)]
        commit: String,
    },
    ArtifactImport {
        artifact: Uuid,
        path: String,
        version: String,
        #[serde(default)]
        commit: String,
    },
    FileMove {
        file: Uuid,
        path: String,
    },
    FileDelete {
        file: Uuid,
    },
    FileShare {
        files: BTreeSet<Uuid>,
        recipient: Uuid,
    },
    ShareVersions {
        files: BTreeSet<Uuid>,
        recipient: Uuid,
        hours: u32,
    },
    ShareRevoke {
        share: Uuid,
    },
    ShareSave {
        share: Uuid,
        path: String,
    },
    StorageDistribute {
        plan: Plan,
    },
    TestPlanCreate {
        plan: Plan,
    },
    /// Hold an immutable manual/verification plan until the selected
    /// member accepts with their own launch and execution permissions.
    TestSubmit {
        plan_id: Uuid,
        assignee: Uuid,
        #[serde(default)]
        inputs: Option<Vec<Uuid>>,
    },
    TestRun {
        plan_id: Uuid,
        #[serde(default)]
        inputs: Option<Vec<Uuid>>,
    },
    TestRetryFailed {
        run: Uuid,
    },
    TestResults {
        run: Uuid,
        #[serde(default)]
        compare: Option<Uuid>,
    },
    TestDecide {
        run: Uuid,
        #[serde(default)]
        step: Option<Uuid>,
        decision: Decision,
        #[serde(default)]
        note: String,
    },
    History {
        #[serde(default)]
        before: Option<i64>,
    },
}
impl Command {
    /// Read operations never allocate a sandbox or transfer a file.
    pub fn read_only(&self) -> bool {
        matches!(
            self,
            Self::StorageList { .. } | Self::TestResults { .. } | Self::History { .. }
        )
    }
}
