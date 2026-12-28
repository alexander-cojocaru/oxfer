//! SFTP backend implementing [`oxfer_core::RemoteFs`].

mod client;
mod deadline;
mod fs;
mod shell;
mod tunnel;

pub use client::{Auth, ConnectOptions, HostKeyDecision, HostKeyPrompt, HostKeyVerifier};
pub use fs::SftpFs;
pub use tunnel::{Forward, SshTunnel};
