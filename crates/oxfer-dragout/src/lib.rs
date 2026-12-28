//! Starts a native drag from the app window, so files can be dropped into
//! Finder or Explorer (or any other program that takes files).
//!
//! Files that already exist are dragged as they are. Files that still have to
//! be downloaded are *promised*: the drop target says where it wants them (or
//! asks for their content), and only then does [`Promise::fetch`] run. macOS
//! does this with file promises, Windows with virtual files.
//!
//! On other systems [`start`] reports that dragging out is not supported.

use std::ffi::c_void;
use std::io;
use std::path::{Path, PathBuf};
#[cfg(any(target_os = "macos", windows, test))]
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

/// A dragged file or folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub name: String,
    pub is_dir: bool,
}

/// An item or anything below it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeEntry {
    /// Path components, starting with the name of a top level item.
    pub path: Vec<String>,
    pub is_dir: bool,
    pub size: u64,
}

/// Files that are only downloaded once they are dropped. All methods are
/// called from background threads and may block.
pub trait Promise: Send + Sync + 'static {
    /// The top level items.
    fn items(&self) -> Vec<Item>;
    /// Everything that will be dropped, folders before their contents.
    fn tree(&self) -> io::Result<Vec<TreeEntry>>;
    /// Download the top level items with these indices into `dir`, keeping
    /// their names.
    fn fetch(&self, items: &[usize], dir: &Path) -> io::Result<()>;
}

pub enum Payload {
    /// Absolute paths of existing files and folders.
    Files(Vec<PathBuf>),
    Promise(Arc<dyn Promise>),
}

/// Called once the drag is over, whether or not something was dropped.
pub type Ended = Box<dyn FnOnce()>;

/// Starts dragging `payload`. Does nothing but call `ended` if the mouse button
/// has already been released. On errors `ended` is not called.
///
/// Must be called on the main thread while the left button is held down.
/// `view` is the window's `NSView` on macOS and unused elsewhere.
///
/// # Safety
///
/// On macOS `view` must point to a live `NSView`.
pub unsafe fn start(view: *mut c_void, payload: Payload, ended: Ended) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    return macos::start(view, payload, ended);
    #[cfg(windows)]
    {
        let _ = view;
        windows::start(payload, ended)
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = (view, payload, ended);
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "dragging files out is only supported on macOS and Windows",
        ))
    }
}

/// Whether `name` can be used as a single file name in a drop target; guards
/// against server supplied names that would end up somewhere else.
pub fn safe_name(name: &str) -> bool {
    !matches!(name, "" | "." | "..") && !name.contains(['/', '\\', '\0'])
}

/// A name no other drag (of this or another process) is using.
#[cfg(any(target_os = "macos", windows, test))]
pub(crate) fn staging_name() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    format!(".oxfer-drag-{}-{n}", std::process::id())
}

/// Downloads item `index` to exactly `dest`, whose file name may differ from
/// the item's (Finder renames to avoid overwriting). The download happens in a
/// hidden folder next to `dest`, so nothing half finished has the final name.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn place(promise: &dyn Promise, index: usize, dest: &Path) -> io::Result<()> {
    let invalid = |what: &str| io::Error::new(io::ErrorKind::InvalidInput, what.to_string());
    let name = promise
        .items()
        .get(index)
        .map(|i| i.name.clone())
        .filter(|n| safe_name(n))
        .ok_or_else(|| invalid("unusable file name"))?;
    let parent = dest.parent().ok_or_else(|| invalid("no target folder"))?;
    let staging = parent.join(staging_name());
    std::fs::create_dir(&staging)?;
    let result = promise
        .fetch(&[index], &staging)
        .and_then(|()| std::fs::rename(staging.join(&name), dest));
    let _ = std::fs::remove_dir_all(&staging);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake {
        fail: bool,
    }

    impl Promise for Fake {
        fn items(&self) -> Vec<Item> {
            vec![Item {
                name: "a.txt".into(),
                is_dir: false,
            }]
        }
        fn tree(&self) -> io::Result<Vec<TreeEntry>> {
            Ok(Vec::new())
        }
        fn fetch(&self, _: &[usize], dir: &Path) -> io::Result<()> {
            std::fs::write(dir.join("a.txt"), "content")?;
            if self.fail {
                return Err(io::Error::other("connection lost"));
            }
            Ok(())
        }
    }

    fn scratch() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("oxfer-test{}", staging_name()));
        std::fs::create_dir(&dir).unwrap();
        dir
    }

    fn names(dir: &Path) -> Vec<String> {
        std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn places_the_download_under_the_requested_name() {
        let dir = scratch();
        place(&Fake { fail: false }, 0, &dir.join("a 2.txt")).unwrap();
        assert_eq!(names(&dir), ["a 2.txt"]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_failed_download_leaves_nothing_behind() {
        let dir = scratch();
        assert!(place(&Fake { fail: true }, 0, &dir.join("a.txt")).is_err());
        assert!(names(&dir).is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn rejects_names_that_leave_the_folder() {
        for bad in ["", ".", "..", "a/b", "..\\x"] {
            assert!(!safe_name(bad), "{bad:?}");
        }
        assert!(safe_name("..a b.txt"));
    }
}
