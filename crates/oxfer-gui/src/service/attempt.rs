//! Connection attempts the user can cancel while they are running.

use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex, MutexGuard};

use async_trait::async_trait;
use tokio_util::sync::CancellationToken;

use super::error::{ServiceError, ServiceResult};
use super::prompt::{Prompt, PromptAnswer, Prompter};

/// The running attempts by the id the UI chose for them.
#[derive(Default)]
pub(crate) struct Attempts(Mutex<HashMap<u64, CancellationToken>>);

impl Attempts {
    fn lock(&self) -> MutexGuard<'_, HashMap<u64, CancellationToken>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Run what `connect` returns until it is done or [`cancel`](Self::cancel)
    /// is called with `id`. `connect` must ask its questions through the
    /// prompter it is given: cancelling closes an open question.
    pub async fn run<T, F>(
        &self,
        id: u64,
        prompter: Arc<dyn Prompter>,
        connect: impl FnOnce(Arc<dyn Prompter>) -> F,
    ) -> ServiceResult<T>
    where
        F: Future<Output = ServiceResult<T>>,
    {
        let token = CancellationToken::new();
        self.lock().insert(id, token.clone());
        let _running = Running { attempts: self, id };
        let prompter = Arc::new(CancellablePrompter {
            inner: prompter,
            token: token.clone(),
        });
        tokio::select! {
            biased;
            () = token.cancelled() => Err(ServiceError::cancelled()),
            r = connect(prompter) => r,
        }
    }

    /// Does nothing if the attempt is already over.
    pub fn cancel(&self, id: u64) {
        if let Some(token) = self.lock().get(&id) {
            token.cancel();
        }
    }
}

struct Running<'a> {
    attempts: &'a Attempts,
    id: u64,
}

impl Drop for Running<'_> {
    fn drop(&mut self) {
        self.attempts.lock().remove(&self.id);
    }
}

/// Dismisses its questions once the attempt is cancelled. Dropping the attempt
/// is not enough: the SSH host key is asked about from a separate task.
struct CancellablePrompter {
    inner: Arc<dyn Prompter>,
    token: CancellationToken,
}

#[async_trait]
impl Prompter for CancellablePrompter {
    async fn ask(&self, prompt: Prompt) -> PromptAnswer {
        tokio::select! {
            biased;
            () = self.token.cancelled() => PromptAnswer::Cancel,
            answer = self.inner.ask(prompt) => answer,
        }
    }
}
