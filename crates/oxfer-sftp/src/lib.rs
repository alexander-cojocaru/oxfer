//! SFTP backend implementing [`oxfer_core::RemoteFs`].

mod client;
mod deadline;
mod fs;
mod shell;

pub use client::{Auth, ConnectOptions, HostKeyDecision, HostKeyPrompt, HostKeyVerifier};
pub use fs::SftpFs;
