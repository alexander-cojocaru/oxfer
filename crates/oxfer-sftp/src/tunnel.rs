//! SSH port forwarding: a connection used to reach other TCP services through
//! the server, either directly or through a port on this computer.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use oxfer_core::{Error, Result};
use russh::client::{Handle, Msg};
use russh::ChannelStream;
use tokio::net::{TcpListener, TcpStream};
use tokio::task::{JoinHandle, JoinSet};

use crate::client::{establish, Handler, Keepalive, Opening};
use crate::ConnectOptions;

/// How often a [`Forward`] checks that the SSH connection is still there.
const ALIVE_CHECK: Duration = Duration::from_secs(1);

/// An SSH connection for forwarding. Dropping it closes the connection and
/// every stream opened through it.
pub struct SshTunnel {
    ssh: Handle<Handler>,
    // Keeps the jump hosts' connections alive.
    _hops: Keepalive,
}

impl SshTunnel {
    /// Connect and sign in (no SFTP, no shell).
    pub async fn connect(opts: ConnectOptions) -> Result<Self> {
        let mut opening = Opening::default();
        let ssh = establish(&opts, &mut opening).await?;
        if let Some(socket) = opening.socket.take() {
            socket.disarm();
        }
        Ok(Self {
            ssh,
            _hops: opening.keep,
        })
    }

    pub fn is_closed(&self) -> bool {
        self.ssh.is_closed()
    }

    /// A connection to `host:port` as seen from the server (`127.0.0.1` is the
    /// server itself).
    pub async fn open(&self, host: &str, port: u16) -> Result<ChannelStream<Msg>> {
        self.channel(host, port, 0).await
    }

    async fn channel(&self, host: &str, port: u16, from: u16) -> Result<ChannelStream<Msg>> {
        let channel = self
            .ssh
            .channel_open_direct_tcpip(host, port.into(), "127.0.0.1", from.into())
            .await
            .map_err(|e| {
                Error::Connection(format!(
                    "the SSH server cannot forward to {host}:{port}: {e}"
                ))
            })?;
        Ok(channel.into_stream())
    }

    /// Forward every connection made to `listener` to `host:port`, until the
    /// returned [`Forward`] is dropped or the SSH connection ends.
    pub fn forward(self, listener: TcpListener, host: String, port: u16) -> Forward {
        let error = Arc::new(Mutex::new(None));
        let task = tokio::spawn(accept(self, listener, host, port, error.clone()));
        Forward { task, error }
    }
}

type LastError = Arc<Mutex<Option<String>>>;

async fn accept(ssh: SshTunnel, listener: TcpListener, host: String, port: u16, error: LastError) {
    let ssh = Arc::new(ssh);
    let host: Arc<str> = host.into();
    // Aborting this task drops the set, which ends the open connections.
    let mut open = JoinSet::new();
    let mut alive = tokio::time::interval(ALIVE_CHECK);
    loop {
        tokio::select! {
            accepted = listener.accept() => match accepted {
                Ok((socket, peer)) => {
                    let (ssh, host, error) = (ssh.clone(), host.clone(), error.clone());
                    open.spawn(async move {
                        let result = pipe(&ssh, socket, &host, port, peer.port()).await;
                        *error.lock().unwrap_or_else(|e| e.into_inner()) =
                            result.err().map(|e| e.to_string());
                    });
                }
                Err(e) => {
                    tracing::warn!("cannot accept a tunnel connection: {e}");
                    tokio::time::sleep(ALIVE_CHECK).await;
                }
            },
            Some(_) = open.join_next() => {}
            _ = alive.tick() => if ssh.is_closed() {
                break;
            },
        }
    }
}

/// Copy between `socket` and a new channel. Fails only if the channel cannot
/// be opened.
async fn pipe(
    ssh: &SshTunnel,
    mut socket: TcpStream,
    host: &str,
    port: u16,
    from: u16,
) -> Result<()> {
    let mut channel = ssh.channel(host, port, from).await?;
    if let Err(e) = tokio::io::copy_bidirectional(&mut socket, &mut channel).await {
        tracing::debug!("tunnel connection ended: {e}");
    }
    Ok(())
}

/// A running local port forwarding. Dropping it stops listening and closes
/// the SSH connection.
pub struct Forward {
    task: JoinHandle<()>,
    error: LastError,
}

impl Forward {
    /// The SSH connection was lost; nothing is listening any more.
    pub fn is_closed(&self) -> bool {
        self.task.is_finished()
    }

    /// Why the most recent connection through the tunnel failed, if it did.
    pub fn last_error(&self) -> Option<String> {
        self.error.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

impl Drop for Forward {
    fn drop(&mut self) {
        self.task.abort();
    }
}
