//! Sandbox-local execution agent. Never start this daemon as a host task runner.
#[cfg(any(target_os = "linux", test))]
mod command_events;
pub mod filesystem;
#[cfg(target_os = "linux")]
pub mod resolver;
#[cfg(target_os = "linux")]
pub mod service;
