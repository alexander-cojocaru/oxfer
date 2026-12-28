//! SSH tunnels: a port on this computer forwarded through a profile's server.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use oxfer_sftp::Forward;
use serde::{Deserialize, Serialize};
use tokio::net::TcpListener;

use super::connect::{self, ConnectEnv};
use super::error::{ServiceError, ServiceResult};
use super::profiles::ProfileStore;
use super::prompt::Prompter;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TunnelRequest {
    /// SFTP profile whose SSH server forwards the connections.
    pub profile: String,
    /// Port on this computer; `None` picks a free one.
    #[serde(default)]
    pub local_port: Option<u16>,
    /// Where the server connects to; `localhost` is the server itself.
    pub host: String,
    pub port: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TunnelInfo {
    pub id: u64,
    pub profile: String,
    pub local_port: u16,
    pub host: String,
    pub port: u16,
    /// The SSH connection was lost.
    pub closed: bool,
    /// Why the last connection through the tunnel failed.
    pub error: Option<String>,
}

#[derive(Default)]
pub(crate) struct TunnelHub {
    next: AtomicU64,
    open: Mutex<BTreeMap<u64, (TunnelInfo, Forward)>>,
}

impl TunnelHub {
    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<u64, (TunnelInfo, Forward)>> {
        self.open.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) async fn open(
        &self,
        env: &ConnectEnv,
        profiles: &ProfileStore,
        req: TunnelRequest,
        prompter: Arc<dyn Prompter>,
    ) -> ServiceResult<TunnelInfo> {
        let host = req.host.trim().to_string();
        if host.is_empty() || req.port == 0 {
            return Err(ServiceError::invalid("the tunnel needs a host and a port"));
        }
        // Before signing in, so that a port in use is reported right away.
        // Only programs on this computer can use the tunnel.
        let wanted = req.local_port.unwrap_or(0);
        let listener = TcpListener::bind(("127.0.0.1", wanted))
            .await
            .map_err(|e| ServiceError::new("io", format!("cannot use local port {wanted}: {e}")))?;
        let local_port = listener.local_addr()?.port();
        let ssh = connect::open_tunnel(env, profiles, &req.profile, prompter).await?;
        let info = TunnelInfo {
            id: self.next.fetch_add(1, Ordering::Relaxed) + 1,
            profile: req.profile,
            local_port,
            host: host.clone(),
            port: req.port,
            closed: false,
            error: None,
        };
        let forward = ssh.forward(listener, host, req.port);
        self.lock().insert(info.id, (info.clone(), forward));
        Ok(info)
    }

    pub(crate) fn list(&self) -> Vec<TunnelInfo> {
        self.lock()
            .values()
            .map(|(info, forward)| TunnelInfo {
                closed: forward.is_closed(),
                error: forward.last_error(),
                ..info.clone()
            })
            .collect()
    }

    pub(crate) fn close(&self, id: u64) {
        self.lock().remove(&id);
    }
}
