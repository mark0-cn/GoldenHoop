//! Request, response and event types for the GoldenHoop sandbox API.
//!
//! Use these types to construct requests or decode responses in a transport of
//! your choice. For a client that sends requests and waits for their outcomes,
//! see the [Rust SDK quick start](https://github.com/mark0-cn/GoldenHoop/blob/main/docs/quickstart-rust.md).
//!
//! # Create a sandbox request
//!
//! Select an available [`RuntimeProfile`] from the installation and use its
//! exact identifier. Defaults include one CPU core, 1 GiB of memory, 256 tasks,
//! a 30-minute lifetime and denied outbound access.
//!
//! ```
//! use goldenhoop_protocol::{Capability, CommandSpec, CreateSandbox, NetworkAction};
//!
//! let mut sandbox = CreateSandbox::new("local-runc-dev", "debian:bookworm-slim");
//! sandbox.ttl_seconds = 300;
//! sandbox.required_capabilities.insert(Capability::Commands);
//! let body = serde_json::to_value(&sandbox)?;
//! assert_eq!(body["ttl_seconds"], 300);
//! assert_eq!(sandbox.network.default_action, NetworkAction::Deny);
//!
//! // Submit the command once the selected sandbox is running.
//! let command = CommandSpec::new(["/bin/echo", "hello from GoldenHoop"]);
//! assert_eq!(command.cwd, "/workspace");
//! # Ok::<(), serde_json::Error>(())
//! ```
//!
//! # Read outcomes
//!
//! Creation returns a [`SandboxCreated`]. Its [`Operation`] tracks provisioning
//! and its [`Sandbox`] identifies the resource. For a command, check
//! [`Execution::state`] for [`ExecutionState::Succeeded`]. Other terminal states
//! include failure, cancellation and timeout. After terminating the sandbox,
//! check both its lifecycle and its cleanup record. Collection can succeed
//! even when the workload failed.
//!
//! ```
//! use goldenhoop_protocol::{CleanupState, SandboxState};
//!
//! fn is_collected(state: SandboxState, cleanup: CleanupState) -> bool {
//!     matches!(state, SandboxState::Terminated | SandboxState::Failed)
//!         && cleanup == CleanupState::Complete
//! }
//!
//! assert!(!is_collected(SandboxState::Failed, CleanupState::Pending));
//! assert!(is_collected(SandboxState::Failed, CleanupState::Complete));
//! ```
//!
//! # Other entry points
//!
//! - [`SessionSpec`] starts an interactive process. [`CodeContextSpec`] opens a
//!   persistent language kernel. [`CreateIsolatedSession`] creates a child sandbox.
//! - [`CreateArtifact`] retains a workspace file. [`CreateVolume`] provisions
//!   persistent storage. [`CreateSnapshot`] captures runtime state for restoration.
//! - [`NetworkPolicy`] describes requested egress. [`ApiError`] describes a
//!   failed request, and [`domain_schema`] exports the shared OpenAPI schemas.
//!
//! [`AgentRequest`], [`AgentReply`] and [`NvidiaProbeReceipt`] are shared with
//! runtime implementers on private channels. HTTP clients use the public resource
//! types above.

mod agent;
mod artifacts;
pub mod capacity;
mod contexts;
mod desktop;
mod discovery;
mod error;
mod gpu_probe;
mod isolated;
mod jobs;
mod models;
pub mod placement;
pub mod qemu;
mod quota;
mod schema;
mod security;
mod sessions;
mod snapshots;
mod templates;
mod volumes;
mod workbench;
pub mod workflow;

pub use agent::*;
pub use artifacts::*;
pub use contexts::*;
pub use desktop::*;
pub use discovery::*;
pub use error::*;
pub use gpu_probe::*;
pub use isolated::*;
pub use jobs::*;
pub use models::*;
pub use quota::*;
pub use schema::domain_schema;
pub use security::*;
pub use sessions::*;
pub use snapshots::*;
pub use templates::*;
pub use volumes::*;
pub use workbench::*;
