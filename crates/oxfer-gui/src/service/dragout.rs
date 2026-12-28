//! Dragging files out of the window: local ones are handed over as they are,
//! remote ones are downloaded once they are dropped.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use oxfer_core::{EntryKind, RemotePath};
use oxfer_dragout::{safe_name, Item, Payload, Promise, TreeEntry};
use tokio::runtime::Handle;

use super::error::{ServiceError, ServiceResult};
use super::manager::{check_path, SessionManager, LOCAL_SESSION};
use super::prompt::Prompter;
use super::transfers::{OverwriteDto, TransferOptionsDto, TransferRequest};

/// Remote files being dragged; [`Promise`]'s methods block their caller.
struct Remote {
    svc: Arc<SessionManager>,
    session: String,
    paths: Vec<RemotePath>,
    items: Vec<Item>,
    runtime: Handle,
    prompter: Arc<dyn Prompter>,
}

impl Promise for Remote {
    fn items(&self) -> Vec<Item> {
        self.items.clone()
    }

    fn tree(&self) -> io::Result<Vec<TreeEntry>> {
        self.runtime.block_on(async {
            let fs = self
                .svc
                .live_fs(&self.session)
                .await
                .map_err(io::Error::other)?;
            let mut out = Vec::new();
            // Depth first, so folders are listed before their contents.
            let mut todo: Vec<(RemotePath, TreeEntry)> = Vec::new();
            for (path, item) in self.paths.iter().zip(&self.items).rev() {
                let size = match item.is_dir {
                    true => 0,
                    false => fs.stat(path).await.map_err(io::Error::other)?.size,
                };
                let entry = TreeEntry {
                    path: vec![item.name.clone()],
                    is_dir: item.is_dir,
                    size,
                };
                todo.push((path.clone(), entry));
            }
            while let Some((path, entry)) = todo.pop() {
                if entry.is_dir {
                    let children = fs.list(&path).await.map_err(io::Error::other)?;
                    for child in children.iter().rev() {
                        // Like the transfer: no links, nothing that could
                        // end up outside the target.
                        let wanted = matches!(child.kind, EntryKind::File | EntryKind::Dir);
                        if !wanted || !safe_name(child.name()) {
                            continue;
                        }
                        let mut names = entry.path.clone();
                        names.push(child.name().to_string());
                        let is_dir = child.kind == EntryKind::Dir;
                        todo.push((
                            child.path.clone(),
                            TreeEntry {
                                path: names,
                                is_dir,
                                size: if is_dir { 0 } else { child.size },
                            },
                        ));
                    }
                }
                out.push(entry);
            }
            Ok(out)
        })
    }

    fn fetch(&self, items: &[usize], dir: &Path) -> io::Result<()> {
        let sources = items
            .iter()
            .filter_map(|&i| self.paths.get(i))
            .map(|p| p.to_string())
            .collect();
        let request = TransferRequest {
            src_session: self.session.clone(),
            dst_session: LOCAL_SESSION.into(),
            sources,
            dest_dir: RemotePath::from_local(&dir.to_string_lossy()).to_string(),
            // The target folder is new and empty.
            options: TransferOptionsDto {
                overwrite: OverwriteDto::Overwrite,
                // As many files at once as the window starts with.
                concurrency: Some(8),
                ..Default::default()
            },
        };
        self.runtime.block_on(async {
            let id = self
                .svc
                .start_transfer(request, self.prompter.clone())
                .await
                .map_err(io::Error::other)?;
            // Its target folder is gone afterwards.
            self.svc.forbid_retry(id);
            while !self.svc.is_transfer_done(id).map_err(io::Error::other)? {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            match self.svc.transfer_succeeded(id) {
                true => Ok(()),
                false => Err(io::Error::other("the download did not finish")),
            }
        })
    }
}

impl SessionManager {
    /// What to hand to the operating system when `paths` of `session` are
    /// dragged out of the window. Must be called on a Tokio runtime.
    pub async fn drag_payload(
        self: &Arc<Self>,
        session: &str,
        paths: &[String],
        prompter: Arc<dyn Prompter>,
    ) -> ServiceResult<Payload> {
        if paths.is_empty() {
            return Err(ServiceError::invalid("nothing to drag"));
        }
        if session == LOCAL_SESSION {
            return Ok(Payload::Files(paths.iter().map(PathBuf::from).collect()));
        }
        let fs = self.live_fs(session).await?;
        let mut items = Vec::new();
        let mut remote = Vec::new();
        for path in paths {
            let path = check_path(path)?;
            let name = path.file_name().unwrap_or_default().to_string();
            if !safe_name(&name) {
                return Err(ServiceError::invalid(format!("cannot drag {path}")));
            }
            let is_dir = fs.stat(&path).await?.is_dir();
            items.push(Item { name, is_dir });
            remote.push(path);
        }
        Ok(Payload::Promise(Arc::new(Remote {
            svc: self.clone(),
            session: session.to_string(),
            paths: remote,
            items,
            runtime: Handle::current(),
            prompter,
        })))
    }
}
