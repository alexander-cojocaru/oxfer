//! `NSDraggingSession` with file URLs or `NSFilePromiseProvider`s.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::ffi::c_void;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;

use block2::DynBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{define_class, msg_send, AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSDragOperation, NSDraggingContext, NSDraggingItem, NSDraggingSession, NSDraggingSource,
    NSEvent, NSEventModifierFlags, NSEventType, NSFilePromiseProvider,
    NSFilePromiseProviderDelegate, NSImage, NSPasteboardWriting, NSView, NSWorkspace,
};
use objc2_foundation::{
    NSArray, NSError, NSObject, NSObjectProtocol, NSOperationQueue, NSPoint, NSProcessInfo, NSRect,
    NSSize, NSString, NSURL,
};

use crate::{Ended, Payload, Promise};

struct DelegateIvars {
    promise: Arc<dyn Promise>,
    index: usize,
    name: String,
    queue: Retained<NSOperationQueue>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements and the ivars are only
    // read after construction.
    #[unsafe(super(NSObject))]
    #[name = "OxferFilePromiseDelegate"]
    #[ivars = DelegateIvars]
    struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    unsafe impl NSFilePromiseProviderDelegate for Delegate {
        #[unsafe(method_id(filePromiseProvider:fileNameForType:))]
        fn file_name(&self, _: &NSFilePromiseProvider, _: &NSString) -> Retained<NSString> {
            NSString::from_str(&self.ivars().name)
        }

        // Runs on `queue`, so blocking does not freeze the window.
        #[unsafe(method(filePromiseProvider:writePromiseToURL:completionHandler:))]
        fn write(
            &self,
            _: &NSFilePromiseProvider,
            url: &NSURL,
            done: &DynBlock<dyn Fn(*mut NSError)>,
        ) {
            let ivars = self.ivars();
            let result = match url.path() {
                Some(path) => crate::place(
                    ivars.promise.as_ref(),
                    ivars.index,
                    &PathBuf::from(path.to_string()),
                ),
                None => Err(io::ErrorKind::InvalidInput.into()),
            };
            match result {
                Ok(()) => done.call((std::ptr::null_mut(),)),
                Err(_) => {
                    // The transfer list shows what went wrong; Finder only has
                    // to know that there is no file.
                    let domain = NSString::from_str("dev.oxfer.app");
                    let error = unsafe { NSError::errorWithDomain_code_userInfo(&domain, 1, None) };
                    done.call((Retained::as_ptr(&error).cast_mut(),));
                }
            }
        }

        #[unsafe(method_id(operationQueueForFilePromiseProvider:))]
        fn queue(&self, _: &NSFilePromiseProvider) -> Retained<NSOperationQueue> {
            self.ivars().queue.clone()
        }
    }
);

define_class!(
    // SAFETY: NSObject has no subclassing requirements.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OxferDragSource"]
    #[ivars = Cell<Option<Ended>>]
    struct Source;

    unsafe impl NSObjectProtocol for Source {}

    unsafe impl NSDraggingSource for Source {
        // Copy only: dropping must never move or delete the originals.
        #[unsafe(method(draggingSession:sourceOperationMaskForDraggingContext:))]
        fn operations(&self, _: &NSDraggingSession, _: NSDraggingContext) -> NSDragOperation {
            NSDragOperation::Copy
        }

        #[unsafe(method(draggingSession:endedAtPoint:operation:))]
        fn ended(&self, _: &NSDraggingSession, _: NSPoint, _: NSDragOperation) {
            if let Some(ended) = self.ivars().take() {
                ended();
            }
        }
    }
);

/// How many past drags keep their providers alive; a drop target may ask for
/// the files long after the drag ended.
const KEPT: usize = 16;

thread_local! {
    static KEEP: RefCell<VecDeque<Vec<Retained<NSFilePromiseProvider>>>> = RefCell::default();
}

fn delegate(
    promise: &Arc<dyn Promise>,
    index: usize,
    name: &str,
    queue: &Retained<NSOperationQueue>,
) -> Retained<Delegate> {
    let this = Delegate::alloc().set_ivars(DelegateIvars {
        promise: promise.clone(),
        index,
        name: name.to_string(),
        queue: queue.clone(),
    });
    unsafe { msg_send![super(this), init] }
}

#[allow(deprecated)] // iconForFileType: its replacement needs a newer macOS
fn type_icon(kind: &str) -> Retained<NSImage> {
    NSWorkspace::sharedWorkspace().iconForFileType(&NSString::from_str(kind))
}

/// What goes on the pasteboard, with the icon shown under the mouse.
type Writer = (
    Retained<ProtocolObject<dyn NSPasteboardWriting>>,
    Retained<NSImage>,
);

fn writers(payload: Payload) -> Vec<Writer> {
    match payload {
        Payload::Files(paths) => paths
            .iter()
            .map(|p| {
                let path = NSString::from_str(&p.to_string_lossy());
                let url = NSURL::fileURLWithPath(&path);
                let icon = NSWorkspace::sharedWorkspace().iconForFile(&path);
                (ProtocolObject::from_retained(url), icon)
            })
            .collect(),
        Payload::Promise(promise) => {
            let queue = NSOperationQueue::new();
            // One download at a time; each one already runs files in parallel.
            queue.setMaxConcurrentOperationCount(1);
            let mut kept = Vec::new();
            let out = promise
                .items()
                .iter()
                .enumerate()
                .map(|(index, item)| {
                    let extension = item.name.rsplit_once('.').map_or("", |(_, e)| e);
                    let (uti, icon) = if item.is_dir {
                        ("public.folder", type_icon("public.folder"))
                    } else {
                        ("public.data", type_icon(extension))
                    };
                    let delegate = delegate(&promise, index, &item.name, &queue);
                    let provider = NSFilePromiseProvider::initWithFileType_delegate(
                        NSFilePromiseProvider::alloc(),
                        &NSString::from_str(uti),
                        ProtocolObject::from_ref(&*delegate),
                    );
                    // The delegate property is weak; userInfo keeps it alive.
                    let object: &AnyObject = &delegate;
                    unsafe { provider.setUserInfo(Some(object)) };
                    kept.push(provider.clone());
                    (ProtocolObject::from_retained(provider), icon)
                })
                .collect();
            KEEP.with_borrow_mut(|keep| {
                keep.push_back(kept);
                if keep.len() > KEPT {
                    keep.pop_front();
                }
            });
            out
        }
    }
}

pub(crate) unsafe fn start(view: *mut c_void, payload: Payload, ended: Ended) -> io::Result<()> {
    let mtm = MainThreadMarker::new()
        .ok_or_else(|| io::Error::other("drag must start on the main thread"))?;
    let view: &NSView = unsafe { view.cast::<NSView>().as_ref() }
        .ok_or_else(|| io::Error::other("the window has no view"))?;
    if NSEvent::pressedMouseButtons() & 1 == 0 {
        ended();
        return Ok(());
    }
    let window = view
        .window()
        .ok_or_else(|| io::Error::other("the view has no window"))?;
    let location: NSPoint = window.mouseLocationOutsideOfEventStream();
    let at = view.convertPoint_fromView(location, None);

    let items: Vec<Retained<NSDraggingItem>> = writers(payload)
        .into_iter()
        .enumerate()
        .map(|(i, (writer, icon))| {
            let item = NSDraggingItem::initWithPasteboardWriter(NSDraggingItem::alloc(), &writer);
            let offset = (i.min(4) * 4) as f64;
            let frame = NSRect::new(
                NSPoint::new(at.x - 16.0 + offset, at.y - 16.0 + offset),
                NSSize::new(32.0, 32.0),
            );
            let icon: &AnyObject = &icon;
            unsafe { item.setDraggingFrame_contents(frame, Some(icon)) };
            item
        })
        .collect();
    if items.is_empty() {
        ended();
        return Ok(());
    }

    // The drag was requested by the web view, so there is no current AppKit
    // mouse event; make one for the pointer's position.
    let event = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
        NSEventType::LeftMouseDragged,
        location,
        NSEventModifierFlags::empty(),
        NSProcessInfo::processInfo().systemUptime(),
        window.windowNumber(),
        None,
        0,
        1,
        1.0,
    )
    .ok_or_else(|| io::Error::other("cannot start the drag"))?;

    let source = Source::alloc(mtm).set_ivars(Cell::new(Some(ended)));
    let source: Retained<Source> = unsafe { msg_send![super(source), init] };
    let items = NSArray::from_retained_slice(&items);
    view.beginDraggingSessionWithItems_event_source(
        &items,
        &event,
        ProtocolObject::from_ref(&*source),
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use objc2_foundation::NSString;

    use super::*;
    use crate::{Item, TreeEntry};

    struct Fake;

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
            std::fs::write(dir.join("a.txt"), "content")
        }
    }

    /// What Finder does after a drop: ask the delegate to write the file.
    #[test]
    fn delegate_writes_the_promised_file() {
        let dir = std::env::temp_dir().join(format!("oxfer-test{}", crate::staging_name()));
        std::fs::create_dir(&dir).unwrap();
        let target = dir.join("dropped.txt");

        let promise: Arc<dyn Promise> = Arc::new(Fake);
        let delegate = delegate(&promise, 0, "a.txt", &NSOperationQueue::new());
        let provider = NSFilePromiseProvider::initWithFileType_delegate(
            NSFilePromiseProvider::alloc(),
            &NSString::from_str("public.data"),
            ProtocolObject::from_ref(&*delegate),
        );
        let url = NSURL::fileURLWithPath(&NSString::from_str(&target.to_string_lossy()));
        let done = block2::RcBlock::new(|error: *mut NSError| assert!(error.is_null()));
        let _: () = unsafe {
            msg_send![
                &delegate,
                filePromiseProvider: &*provider,
                writePromiseToURL: &*url,
                completionHandler: &*done
            ]
        };
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "content");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
