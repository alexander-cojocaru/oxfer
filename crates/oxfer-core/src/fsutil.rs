use crate::{Entry, EntryKind, Error, RemoteFs, RemotePath, Result};

/// Remove a file, or a directory with everything below it. Symlinks are
/// removed, never followed.
pub async fn remove_all(fs: &dyn RemoteFs, path: &RemotePath) -> Result<()> {
    // Post-order walk with an explicit stack: (path, children already queued).
    let mut stack = vec![(path.clone(), false)];
    while let Some((p, expanded)) = stack.pop() {
        let entry = fs.lstat(&p).await?;
        if entry.kind != EntryKind::Dir || expanded {
            fs.remove(&p).await?;
            continue;
        }
        stack.push((p.clone(), true));
        for child in fs.list(&p).await? {
            // Guard against backends reporting paths outside `p`.
            if child.path == p.join(child.name()) {
                stack.push((child.path, false));
            }
        }
    }
    Ok(())
}

/// Create `path` and any missing parent directories. Succeeds if `path` is
/// already a directory; fails if it, or a parent, exists as a non-directory.
pub async fn mkdir_all(fs: &dyn RemoteFs, path: &RemotePath) -> Result<()> {
    // Walk up to the nearest existing ancestor, then create downwards.
    let mut missing = Vec::new();
    let mut cur = path.normalize();
    loop {
        match fs.stat(&cur).await {
            Ok(e) if e.is_dir() => break,
            Ok(_) => return Err(Error::AlreadyExists(cur)),
            Err(Error::NotFound(_)) => {
                let Some(parent) = cur.parent() else { break };
                missing.push(cur);
                cur = parent;
            }
            Err(e) => return Err(e),
        }
    }
    for dir in missing.into_iter().rev() {
        match fs.mkdir(&dir).await {
            // lost a race with another creator
            Err(Error::AlreadyExists(_)) => {}
            r => r?,
        }
    }
    Ok(())
}

/// What [`chmod_all`] should do.
#[derive(Debug, Clone, Copy)]
pub struct Chmod {
    /// Permission bits, at most `0o7777`.
    pub mode: u32,
    /// Keep each entry's setuid, setgid and sticky bits instead of taking
    /// them from `mode`.
    pub keep_special: bool,
    /// Also change everything inside directories.
    pub recursive: bool,
    /// When `recursive`: give directories the execute bit wherever `mode`
    /// lets them be read, so that `644` does not lock folders.
    pub dirs_executable: bool,
}

impl Chmod {
    fn mode_for(&self, entry: &Entry) -> u32 {
        let mut mode = self.mode & 0o7777;
        if self.keep_special {
            mode = (mode & 0o777) | (entry.permissions.unwrap_or(0) & 0o7000);
        }
        if self.recursive && self.dirs_executable && entry.is_dir() {
            mode |= (mode & 0o444) >> 2;
        }
        mode
    }
}

/// Outcome of [`chmod_all`].
#[derive(Debug, Default)]
pub struct ChmodReport {
    pub changed: u64,
    /// Symlinks, which are never changed or followed.
    pub skipped: u64,
    pub failed: u64,
    pub first_error: Option<Error>,
}

impl ChmodReport {
    /// Count a failure, or give up if nothing else can succeed either.
    fn fail(&mut self, e: Error) -> Result<()> {
        if matches!(e, Error::Connection(_) | Error::Unsupported(_)) {
            return Err(e);
        }
        self.failed += 1;
        self.first_error.get_or_insert(e);
        Ok(())
    }
}

/// Change the permissions of `paths`. An entry that cannot be changed is
/// counted in the report and the others are still done.
pub async fn chmod_all(
    fs: &dyn RemoteFs,
    paths: &[RemotePath],
    chmod: Chmod,
) -> Result<ChmodReport> {
    enum Step {
        Visit(Entry),
        /// A directory whose children are done.
        Finish(Entry),
    }

    let mut report = ChmodReport::default();
    let mut stack = Vec::new();
    for path in paths {
        match fs.lstat(path).await {
            Ok(e) => stack.push(Step::Visit(e)),
            Err(e) => report.fail(e)?,
        }
    }
    while let Some(step) = stack.pop() {
        let entry = match step {
            Step::Visit(e) if e.kind == EntryKind::Symlink => {
                report.skipped += 1;
                continue;
            }
            Step::Visit(dir) if chmod.recursive && dir.is_dir() => {
                // Open a locked directory first; `Finish` sets the final mode.
                if let Some(now) = dir.permissions.filter(|p| p & 0o700 != 0o700) {
                    // If this fails, listing or the final change reports why.
                    let _ = fs.set_permissions(&dir.path, now | 0o700).await;
                }
                let children = fs.list(&dir.path).await;
                let path = dir.path.clone();
                stack.push(Step::Finish(dir));
                match children {
                    Ok(children) => {
                        for child in children {
                            // Never leave `path`, whatever the backend reports.
                            let name = child.name();
                            if !matches!(name, "." | "..") && child.path == path.join(name) {
                                stack.push(Step::Visit(child));
                            }
                        }
                    }
                    Err(e) => report.fail(e)?,
                }
                continue;
            }
            Step::Visit(e) | Step::Finish(e) => e,
        };
        match fs
            .set_permissions(&entry.path, chmod.mode_for(&entry))
            .await
        {
            Ok(()) => report.changed += 1,
            Err(e) => report.fail(e)?,
        }
    }
    Ok(report)
}
