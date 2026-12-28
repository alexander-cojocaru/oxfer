//! Time limits for connecting, and closing connections that were given up.

use std::future::Future;
use std::net::Shutdown;
use std::sync::Arc;
use std::time::Duration;

use oxfer_core::{Error, Result};
use tokio::net::TcpStream;
use tokio::sync::watch;
use tokio::time::{sleep_until, timeout_at, Instant};

use crate::HostKeyVerifier;

/// Limits the steps of connecting to one server. The clock stands still while
/// the user is asked about the host key, and starts again after the answer.
pub(crate) struct Deadline {
    server: String,
    /// When the last question was answered; `None` while one is open.
    answered: watch::Sender<Option<Instant>>,
}

impl Deadline {
    pub fn new(host: &str, port: u16) -> Self {
        Self {
            server: format!("{host}:{port}"),
            answered: watch::Sender::new(Some(Instant::now())),
        }
    }

    /// `verifier`, stopping the clock while it runs.
    pub fn pausing(&self, verifier: HostKeyVerifier) -> HostKeyVerifier {
        let answered = self.answered.clone();
        Arc::new(move |prompt| {
            answered.send_replace(None);
            let decision = verifier(prompt);
            answered.send_replace(Some(Instant::now()));
            decision
        })
    }

    /// Run `step`, failing once it takes longer than `limit`.
    pub async fn limit<T>(
        &self,
        limit: Duration,
        step: impl Future<Output = Result<T>>,
    ) -> Result<T> {
        let start = Instant::now();
        let mut answered = self.answered.subscribe();
        let expired = async {
            loop {
                let last = *answered.borrow_and_update();
                match last {
                    // `self` holds a sender, so this only ends with an answer.
                    None => drop(answered.changed().await),
                    Some(t) => {
                        let end = t.max(start) + limit;
                        if Instant::now() >= end {
                            return;
                        }
                        sleep_until(end).await;
                    }
                }
            }
        };
        tokio::select! {
            biased;
            r = step => r,
            () = expired => Err(timed_out(&self.server)),
        }
    }
}

fn timed_out(server: &str) -> Error {
    Error::Connection(format!("timed out connecting to {server}"))
}

/// Connect to the first address of `host` that answers. The time is shared
/// between the addresses, so that an unreachable one (often IPv6) leaves some
/// for the others.
pub(crate) async fn connect_tcp(host: &str, port: u16, limit: Duration) -> Result<TcpStream> {
    let conn_err = |e: std::io::Error| Error::Connection(e.to_string());
    let end = Instant::now() + limit;
    let addrs: Vec<_> = tokio::net::lookup_host((host, port))
        .await
        .map_err(conn_err)?
        .collect();
    let mut last = Error::Connection(format!("no address found for {host}"));
    for (i, addr) in addrs.iter().enumerate() {
        let now = Instant::now();
        let share = end.saturating_duration_since(now) / (addrs.len() - i) as u32;
        match timeout_at(now + share, TcpStream::connect(addr)).await {
            Ok(Ok(stream)) => {
                // Nagle only delays pipelined requests.
                if let Err(e) = stream.set_nodelay(true) {
                    tracing::warn!("cannot set TCP_NODELAY: {e}");
                }
                return Ok(stream);
            }
            Ok(Err(e)) => last = conn_err(e),
            Err(_) => last = timed_out(&format!("{host}:{port}")),
        }
    }
    Err(last)
}

/// Shuts a TCP connection down when dropped. The SSH session runs in a task of
/// its own that would otherwise wait for a silent server forever.
pub(crate) struct ShutdownOnDrop(Option<socket2::Socket>);

impl ShutdownOnDrop {
    pub fn new(stream: &TcpStream) -> Result<Self> {
        let socket = socket2::SockRef::from(stream).try_clone()?;
        Ok(Self(Some(socket)))
    }

    /// Leave the connection open.
    pub fn disarm(mut self) {
        self.0 = None;
    }
}

impl Drop for ShutdownOnDrop {
    fn drop(&mut self) {
        if let Some(socket) = &self.0 {
            let _ = socket.shutdown(Shutdown::Both);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{HostKeyDecision, HostKeyPrompt};

    #[tokio::test]
    async fn time_spent_in_the_verifier_does_not_count() {
        let deadline = Deadline::new("h", 22);
        let verifier = deadline.pausing(Arc::new(|_| {
            std::thread::sleep(Duration::from_millis(600));
            HostKeyDecision::AcceptOnce
        }));
        let step = async {
            let prompt = HostKeyPrompt {
                host: "h".into(),
                port: 22,
                algorithm: String::new(),
                fingerprint: String::new(),
            };
            let d = tokio::task::spawn_blocking(move || verifier(&prompt)).await;
            tokio::time::sleep(Duration::from_millis(50)).await;
            Ok(d.unwrap())
        };
        let limit = Duration::from_millis(300);
        let decision = deadline.limit(limit, step).await.unwrap();
        assert_eq!(decision, HostKeyDecision::AcceptOnce);

        // The clock runs again afterwards.
        let e = deadline
            .limit(limit, std::future::pending::<Result<()>>())
            .await
            .unwrap_err();
        assert!(matches!(e, Error::Connection(m) if m == "timed out connecting to h:22"));
    }
}
