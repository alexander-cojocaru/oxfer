//! OLE drag and drop: `CF_HDROP` for existing files, virtual files
//! (`FileGroupDescriptorW` + `FileContents`) for promised ones.
//!
//! The data object of a promise lives on its own thread. Explorer asks for the
//! content after the drop, and the download it triggers then blocks that thread
//! instead of the one that draws the window.

use std::ffi::OsStr;
use std::io;
use std::mem::ManuallyDrop;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, OnceLock};

use windows::core::{implement, BOOL, HRESULT, PCWSTR};
use windows::Win32::Foundation::{
    DATA_S_SAMEFORMATETC, DRAGDROP_S_CANCEL, DRAGDROP_S_DROP, DRAGDROP_S_USEDEFAULTCURSORS,
    DV_E_FORMATETC, DV_E_LINDEX, E_FAIL, E_NOTIMPL, HGLOBAL, LPARAM, OLE_E_ADVISENOTSUPPORTED,
    POINT, S_OK, WPARAM,
};
use windows::Win32::System::Com::Marshal::CoMarshalInterThreadInterfaceInStream;
use windows::Win32::System::Com::StructuredStorage::CoGetInterfaceAndReleaseStream;
use windows::Win32::System::Com::{
    IAdviseSink, IBindCtx, IDataObject, IDataObject_Impl, IEnumFORMATETC, IEnumSTATDATA, IStream,
    DATADIR_GET, DVASPECT_CONTENT, FORMATETC, STGMEDIUM, STGMEDIUM_0, STGM_READ,
    STGM_SHARE_DENY_WRITE, TYMED_HGLOBAL, TYMED_ISTREAM,
};
use windows::Win32::System::DataExchange::RegisterClipboardFormatW;
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Ole::{
    DoDragDrop, IDropSource, IDropSource_Impl, OleInitialize, OleUninitialize, CF_HDROP,
    DROPEFFECT, DROPEFFECT_COPY,
};
use windows::Win32::System::SystemServices::{MK_LBUTTON, MK_RBUTTON, MODIFIERKEYS_FLAGS};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON};
use windows::Win32::UI::Shell::{
    IDataObjectAsyncCapability, IDataObjectAsyncCapability_Impl, SHCreateStdEnumFmtEtc,
    SHCreateStreamOnFileEx, DROPFILES, FD_ATTRIBUTES, FD_FILESIZE, FD_PROGRESSUI, FD_UNICODE,
    FILEDESCRIPTORW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, GetSystemMetrics, PeekMessageW, PostThreadMessageW,
    TranslateMessage, MSG, PM_NOREMOVE, SM_SWAPBUTTON, WM_QUIT,
};

use crate::{safe_name, Ended, Payload, Promise, TreeEntry};

fn wide(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(Some(0)).collect()
}

fn format_id(name: &str) -> u16 {
    let name = wide(OsStr::new(name));
    unsafe { RegisterClipboardFormatW(PCWSTR(name.as_ptr())) as u16 }
}

fn descriptor_format() -> u16 {
    format_id("FileGroupDescriptorW")
}

fn contents_format() -> u16 {
    format_id("FileContents")
}

fn format(id: u16, tymed: i32) -> FORMATETC {
    FORMATETC {
        cfFormat: id,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: tymed as u32,
    }
}

fn global(bytes: &[u8]) -> windows::core::Result<STGMEDIUM> {
    unsafe {
        let handle: HGLOBAL = GlobalAlloc(GMEM_MOVEABLE, bytes.len())?;
        let target = GlobalLock(handle).cast::<u8>();
        if target.is_null() {
            return Err(E_FAIL.into());
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), target, bytes.len());
        // "Fails" when the lock count drops to zero.
        let _ = GlobalUnlock(handle);
        Ok(STGMEDIUM {
            tymed: TYMED_HGLOBAL.0 as u32,
            u: STGMEDIUM_0 { hGlobal: handle },
            pUnkForRelease: ManuallyDrop::new(None),
        })
    }
}

fn bytes_of<T: Copy>(value: &T) -> &[u8] {
    // SAFETY: only used for the plain, packed Win32 structs below.
    unsafe { std::slice::from_raw_parts((value as *const T).cast(), size_of::<T>()) }
}

/// The `DROPFILES` block behind `CF_HDROP`.
fn drop_files(paths: &[PathBuf]) -> Vec<u8> {
    let header = DROPFILES {
        pFiles: size_of::<DROPFILES>() as u32,
        pt: POINT::default(),
        fNC: false.into(),
        fWide: true.into(),
    };
    let mut out = bytes_of(&header).to_vec();
    for path in paths {
        // Explorer wants backslashes; paths inside oxfer use slashes.
        let path = path.to_string_lossy().replace('/', "\\");
        for unit in wide(OsStr::new(&path)) {
            out.extend(unit.to_le_bytes());
        }
    }
    out.extend([0, 0]);
    out
}

/// The `FILEGROUPDESCRIPTORW` block listing the virtual files.
fn descriptors(tree: &[TreeEntry]) -> windows::core::Result<Vec<u8>> {
    let mut out = (tree.len() as u32).to_le_bytes().to_vec();
    for entry in tree {
        if !entry.path.iter().all(|c| safe_name(c)) {
            return Err(E_FAIL.into());
        }
        let name: Vec<u16> = entry.path.join("\\").encode_utf16().collect();
        let mut descriptor = FILEDESCRIPTORW {
            dwFlags: (FD_ATTRIBUTES.0 | FD_FILESIZE.0 | FD_PROGRESSUI.0 | FD_UNICODE.0) as u32,
            // FILE_ATTRIBUTE_DIRECTORY or FILE_ATTRIBUTE_NORMAL
            dwFileAttributes: if entry.is_dir { 0x10 } else { 0x80 },
            nFileSizeHigh: (entry.size >> 32) as u32,
            nFileSizeLow: entry.size as u32,
            ..Default::default()
        };
        // The array is fixed at MAX_PATH including the terminator.
        let mut file_name = [0u16; 260];
        if name.len() >= file_name.len() {
            return Err(E_FAIL.into());
        }
        file_name[..name.len()].copy_from_slice(&name);
        descriptor.cFileName = file_name;
        out.extend_from_slice(bytes_of(&descriptor));
    }
    Ok(out)
}

enum Content {
    Files(Vec<PathBuf>),
    Virtual(Virtual),
}

struct Virtual {
    promise: Arc<dyn Promise>,
    tree: OnceLock<Option<Vec<TreeEntry>>>,
    /// Folder the files were downloaded into, once asked for.
    staged: OnceLock<Option<PathBuf>>,
}

impl Virtual {
    fn tree(&self) -> windows::core::Result<&[TreeEntry]> {
        self.tree
            .get_or_init(|| self.promise.tree().ok())
            .as_deref()
            .ok_or_else(|| E_FAIL.into())
    }

    /// Everything is downloaded in one go when the first file is read, so the
    /// transfer list shows one transfer per drop.
    fn staged(&self) -> windows::core::Result<&Path> {
        self.staged
            .get_or_init(|| {
                let dir = std::env::temp_dir().join(crate::staging_name());
                std::fs::create_dir(&dir).ok()?;
                let all: Vec<usize> = (0..self.promise.items().len()).collect();
                match self.promise.fetch(&all, &dir) {
                    Ok(()) => Some(dir),
                    Err(_) => {
                        let _ = std::fs::remove_dir_all(&dir);
                        None
                    }
                }
            })
            .as_deref()
            .ok_or_else(|| E_FAIL.into())
    }

    fn open(&self, index: i32) -> windows::core::Result<IStream> {
        let entry = usize::try_from(index)
            .ok()
            .and_then(|i| self.tree().ok()?.get(i))
            .filter(|e| !e.is_dir && e.path.iter().all(|c| safe_name(c)))
            .ok_or_else(|| windows::core::Error::from(DV_E_LINDEX))?;
        let mut path = self.staged()?.to_path_buf();
        path.extend(&entry.path);
        let path = wide(path.as_os_str());
        unsafe {
            SHCreateStreamOnFileEx(
                PCWSTR(path.as_ptr()),
                (STGM_READ | STGM_SHARE_DENY_WRITE).0,
                0,
                false,
                None,
            )
        }
    }
}

// Not agile: calls must arrive on the thread that owns the object.
#[implement(IDataObject, IDataObjectAsyncCapability, Agile = false)]
struct Data {
    content: Content,
    in_operation: AtomicBool,
    /// Thread whose message loop ends with the object.
    owner: Option<u32>,
}

impl Data {
    fn formats(&self) -> Vec<FORMATETC> {
        match self.content {
            Content::Files(_) => vec![format(CF_HDROP.0, TYMED_HGLOBAL.0)],
            Content::Virtual(_) => vec![
                format(descriptor_format(), TYMED_HGLOBAL.0),
                format(contents_format(), TYMED_ISTREAM.0),
            ],
        }
    }

    fn supports(&self, wanted: &FORMATETC) -> bool {
        wanted.dwAspect == DVASPECT_CONTENT.0
            && self
                .formats()
                .iter()
                .any(|f| f.cfFormat == wanted.cfFormat && f.tymed & wanted.tymed != 0)
    }
}

impl Drop for Data {
    fn drop(&mut self) {
        if let Content::Virtual(v) = &self.content {
            if let Some(Some(dir)) = v.staged.get() {
                let _ = std::fs::remove_dir_all(dir);
            }
        }
        if let Some(thread) = self.owner {
            let _ = unsafe { PostThreadMessageW(thread, WM_QUIT, WPARAM(0), LPARAM(0)) };
        }
    }
}

impl IDataObject_Impl for Data_Impl {
    fn GetData(&self, wanted: *const FORMATETC) -> windows::core::Result<STGMEDIUM> {
        let wanted = unsafe { &*wanted };
        if !self.supports(wanted) {
            return Err(DV_E_FORMATETC.into());
        }
        match &self.content {
            Content::Files(paths) => global(&drop_files(paths)),
            Content::Virtual(v) if wanted.cfFormat == descriptor_format() => {
                global(&descriptors(v.tree()?)?)
            }
            Content::Virtual(v) => Ok(STGMEDIUM {
                tymed: TYMED_ISTREAM.0 as u32,
                u: STGMEDIUM_0 {
                    pstm: ManuallyDrop::new(Some(v.open(wanted.lindex)?)),
                },
                pUnkForRelease: ManuallyDrop::new(None),
            }),
        }
    }

    fn GetDataHere(&self, _: *const FORMATETC, _: *mut STGMEDIUM) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn QueryGetData(&self, wanted: *const FORMATETC) -> HRESULT {
        if self.supports(unsafe { &*wanted }) {
            S_OK
        } else {
            DV_E_FORMATETC
        }
    }

    fn GetCanonicalFormatEtc(&self, _: *const FORMATETC, out: *mut FORMATETC) -> HRESULT {
        if let Some(out) = unsafe { out.as_mut() } {
            out.ptd = std::ptr::null_mut();
        }
        DATA_S_SAMEFORMATETC
    }

    fn SetData(
        &self,
        _: *const FORMATETC,
        _: *const STGMEDIUM,
        _: BOOL,
    ) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn EnumFormatEtc(&self, direction: u32) -> windows::core::Result<IEnumFORMATETC> {
        if direction != DATADIR_GET.0 as u32 {
            return Err(E_NOTIMPL.into());
        }
        unsafe { SHCreateStdEnumFmtEtc(&self.formats()) }
    }

    fn DAdvise(
        &self,
        _: *const FORMATETC,
        _: u32,
        _: windows::core::Ref<'_, IAdviseSink>,
    ) -> windows::core::Result<u32> {
        Err(OLE_E_ADVISENOTSUPPORTED.into())
    }

    fn DUnadvise(&self, _: u32) -> windows::core::Result<()> {
        Err(OLE_E_ADVISENOTSUPPORTED.into())
    }

    fn EnumDAdvise(&self) -> windows::core::Result<IEnumSTATDATA> {
        Err(OLE_E_ADVISENOTSUPPORTED.into())
    }
}

/// Lets Explorer copy in the background and show its progress dialog.
impl IDataObjectAsyncCapability_Impl for Data_Impl {
    fn SetAsyncMode(&self, _: BOOL) -> windows::core::Result<()> {
        Ok(())
    }

    fn GetAsyncMode(&self) -> windows::core::Result<BOOL> {
        Ok(matches!(self.content, Content::Virtual(_)).into())
    }

    fn StartOperation(&self, _: windows::core::Ref<'_, IBindCtx>) -> windows::core::Result<()> {
        self.in_operation.store(true, Ordering::SeqCst);
        Ok(())
    }

    fn InOperation(&self) -> windows::core::Result<BOOL> {
        Ok(self.in_operation.load(Ordering::SeqCst).into())
    }

    fn EndOperation(
        &self,
        _: HRESULT,
        _: windows::core::Ref<'_, IBindCtx>,
        _: u32,
    ) -> windows::core::Result<()> {
        self.in_operation.store(false, Ordering::SeqCst);
        Ok(())
    }
}

/// The physical button that acts as the primary one.
fn primary_button() -> (i32, u32) {
    if unsafe { GetSystemMetrics(SM_SWAPBUTTON) } != 0 {
        (VK_RBUTTON.0 as i32, MK_RBUTTON.0)
    } else {
        (VK_LBUTTON.0 as i32, MK_LBUTTON.0)
    }
}

#[implement(IDropSource)]
struct Source;

impl IDropSource_Impl for Source_Impl {
    fn QueryContinueDrag(&self, escape: BOOL, keys: MODIFIERKEYS_FLAGS) -> HRESULT {
        if escape.as_bool() {
            DRAGDROP_S_CANCEL
        } else if keys.0 & (MK_LBUTTON.0 | MK_RBUTTON.0) == 0 {
            DRAGDROP_S_DROP
        } else {
            S_OK
        }
    }

    fn GiveFeedback(&self, _: DROPEFFECT) -> HRESULT {
        DRAGDROP_S_USEDEFAULTCURSORS
    }
}

/// Creates the data object of a promise on a thread of its own and returns a
/// proxy for the calling thread.
fn on_own_thread(promise: Arc<dyn Promise>) -> io::Result<IDataObject> {
    let (tx, rx) = mpsc::channel::<windows::core::Result<usize>>();
    std::thread::Builder::new()
        .name("oxfer-drag".into())
        .spawn(move || unsafe {
            if let Err(e) = OleInitialize(None) {
                let _ = tx.send(Err(e));
                return;
            }
            let mut msg = MSG::default();
            // Make sure the queue exists before anything can post WM_QUIT.
            let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
            let data: IDataObject = Data {
                content: Content::Virtual(Virtual {
                    promise,
                    tree: OnceLock::new(),
                    staged: OnceLock::new(),
                }),
                in_operation: AtomicBool::new(false),
                owner: Some(GetCurrentThreadId()),
            }
            .into();
            let marshalled = CoMarshalInterThreadInterfaceInStream(
                &<IDataObject as windows::core::Interface>::IID,
                &data,
            );
            // From here on only the other side keeps the object alive.
            drop(data);
            let _ = tx.send(marshalled.map(|s| windows::core::Interface::into_raw(s) as usize));
            while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            OleUninitialize();
        })?;
    let stream = rx.recv().map_err(io::Error::other)??;
    unsafe {
        let stream: IStream = windows::core::Interface::from_raw(stream as *mut _);
        let stream = ManuallyDrop::new(stream);
        Ok(CoGetInterfaceAndReleaseStream(&*stream)?)
    }
}

fn files(paths: Vec<PathBuf>) -> IDataObject {
    Data {
        content: Content::Files(paths),
        in_operation: AtomicBool::new(false),
        owner: None,
    }
    .into()
}

pub(crate) fn start(payload: Payload, ended: Ended) -> io::Result<()> {
    let (key, _) = primary_button();
    if unsafe { GetAsyncKeyState(key) } >= 0 {
        ended();
        return Ok(());
    }
    let data = match payload {
        Payload::Files(paths) => files(paths),
        Payload::Promise(promise) => on_own_thread(promise)?,
    };
    let source: IDropSource = Source.into();
    let mut effect = DROPEFFECT::default();
    // Returns once the user drops or cancels.
    unsafe { DoDragDrop(&data, &source, DROPEFFECT_COPY, &mut effect) }
        .ok()
        .map_err(io::Error::from)?;
    ended();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Item;
    use windows::Win32::System::Com::STREAM_SEEK_SET;
    use windows::Win32::System::Ole::ReleaseStgMedium;

    struct Fake;

    impl Promise for Fake {
        fn items(&self) -> Vec<Item> {
            vec![Item {
                name: "dir".into(),
                is_dir: true,
            }]
        }
        fn tree(&self) -> io::Result<Vec<TreeEntry>> {
            Ok(vec![
                TreeEntry {
                    path: vec!["dir".into()],
                    is_dir: true,
                    size: 0,
                },
                TreeEntry {
                    path: vec!["dir".into(), "a.txt".into()],
                    is_dir: false,
                    size: 7,
                },
            ])
        }
        fn fetch(&self, _: &[usize], target: &Path) -> io::Result<()> {
            std::fs::create_dir(target.join("dir"))?;
            std::fs::write(target.join("dir").join("a.txt"), "content")
        }
    }

    unsafe fn read_global(medium: &mut STGMEDIUM, len: usize) -> Vec<u8> {
        let handle = medium.u.hGlobal;
        let bytes = std::slice::from_raw_parts(GlobalLock(handle).cast::<u8>(), len).to_vec();
        let _ = GlobalUnlock(handle);
        ReleaseStgMedium(medium);
        bytes
    }

    /// What a drop target does, through the same cross-thread proxy.
    #[test]
    fn a_target_on_another_thread_reads_the_promised_files() {
        unsafe {
            OleInitialize(None).unwrap();
            let data = on_own_thread(Arc::new(Fake)).unwrap();

            let wanted = format(descriptor_format(), TYMED_HGLOBAL.0);
            assert_eq!(data.QueryGetData(&wanted), S_OK);
            let mut medium = data.GetData(&wanted).unwrap();
            let size = size_of::<FILEDESCRIPTORW>();
            let bytes = read_global(&mut medium, 4 + 2 * size);
            assert_eq!(u32::from_le_bytes(bytes[..4].try_into().unwrap()), 2);
            let second: FILEDESCRIPTORW =
                std::ptr::read_unaligned(bytes[4 + size..].as_ptr().cast());
            let name = second.cFileName;
            let end = name.iter().position(|&c| c == 0).unwrap();
            assert_eq!(String::from_utf16_lossy(&name[..end]), "dir\\a.txt");

            let mut contents = format(contents_format(), TYMED_ISTREAM.0);
            contents.lindex = 1;
            let mut medium = data.GetData(&contents).unwrap();
            {
                let stream = medium.u.pstm.as_ref().unwrap();
                stream.Seek(0, STREAM_SEEK_SET, None).unwrap();
                let mut buf = [0u8; 32];
                let mut read = 0;
                stream
                    .Read(buf.as_mut_ptr().cast(), buf.len() as u32, Some(&mut read))
                    .ok()
                    .unwrap();
                assert_eq!(&buf[..read as usize], b"content");
            }
            ReleaseStgMedium(&mut medium);

            // A folder has no content.
            contents.lindex = 0;
            assert!(data.GetData(&contents).is_err());
        }
    }

    #[test]
    fn existing_files_are_offered_as_a_file_list() {
        unsafe {
            OleInitialize(None).unwrap();
            let data = files(vec![PathBuf::from("C:/x/a.txt")]);
            let wanted = format(CF_HDROP.0, TYMED_HGLOBAL.0);
            let mut medium = data.GetData(&wanted).unwrap();
            let expected = drop_files(&[PathBuf::from("C:\\x\\a.txt")]);
            assert_eq!(read_global(&mut medium, expected.len()), expected);
        }
    }
}
