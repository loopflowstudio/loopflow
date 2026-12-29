#![cfg(target_os = "macos")]
//! Each stream has an immutable root. Changing one watch never interrupts another.
use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr, CString, OsStr};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::Arc;

use super::{FsEvent, FsEventQueue, RootWatcher};

pub(super) struct MacOsFsEvents {
    streams: HashMap<PathBuf, FsEventStream>,
    dispatch: *mut c_void,
    queue: Arc<FsEventQueue>,
}

impl MacOsFsEvents {
    pub(super) fn new(queue: Arc<FsEventQueue>) -> Result<Self, String> {
        // SAFETY: A static label and null attributes create a serial queue.
        let dispatch =
            unsafe { dispatch_queue_create(c"studio.loopflow.observe-fs".as_ptr(), ptr::null()) };
        if dispatch.is_null() {
            return Err("could not create FSEvents dispatch queue".into());
        }
        Ok(Self {
            streams: HashMap::new(),
            dispatch,
            queue,
        })
    }
}

impl Drop for MacOsFsEvents {
    fn drop(&mut self) {
        self.streams.clear();
        // SAFETY: All streams have been invalidated. Release our create reference.
        unsafe { dispatch_release(self.dispatch) };
    }
}

impl RootWatcher for MacOsFsEvents {
    fn watch_root(&mut self, path: &Path) -> Result<(), String> {
        // FSEventStreamStart can succeed even when the directory is missing.
        if !path.is_dir() {
            return Err(format!("path not found: {}", path.display()));
        }
        let name = CString::new(path.as_os_str().as_bytes()).map_err(|error| error.to_string())?;
        let context = Box::new(StreamContext {
            queue: self.queue.clone(),
            root: path.to_owned(),
        });
        // SAFETY: The string and array live through Create. The array retains the
        // CFString via kCFTypeArrayCallBacks. Each create reference is released once.
        // A successful stream owns info until release_context, including callbacks
        // still in flight after invalidation. A null result transfers no ownership.
        let stream = unsafe {
            let string = CFStringCreateWithFileSystemRepresentation(ptr::null(), name.as_ptr());
            if string.is_null() {
                return Err(format!("invalid FSEvents path: {}", path.display()));
            }
            let paths = CFArrayCreate(ptr::null(), &string, 1, &raw const kCFTypeArrayCallBacks);
            CFRelease(string);
            if paths.is_null() {
                return Err("could not create FSEvents path array".into());
            }
            let mut context = FSEventStreamContext {
                version: 0,
                info: Box::into_raw(context).cast(),
                retain: None,
                release: Some(release_context),
                copy_description: None,
            };
            let stream = FSEventStreamCreate(
                ptr::null(),
                receive,
                &mut context,
                paths,
                u64::MAX,
                0.0,
                FILE_EVENTS | NO_DEFER | WATCH_ROOT,
            );
            CFRelease(paths);
            if stream.is_null() {
                drop(Box::from_raw(context.info.cast::<StreamContext>()));
                return Err(format!("FSEventStreamCreate failed for {}", path.display()));
            }
            FSEventStreamSetDispatchQueue(stream, self.dispatch);
            if FSEventStreamStart(stream) == 0 {
                // Stop is only valid after a successful Start.
                FSEventStreamInvalidate(stream);
                FSEventStreamRelease(stream);
                return Err(format!("FSEventStreamStart failed for {}", path.display()));
            }
            FsEventStream(stream)
        };
        self.streams.insert(path.to_owned(), stream);
        Ok(())
    }

    fn unwatch_root(&mut self, path: &Path) -> Result<(), String> {
        self.streams.remove(path);
        Ok(())
    }
}

struct FsEventStream(*mut c_void);

impl Drop for FsEventStream {
    fn drop(&mut self) {
        // SAFETY: Only a started stream is wrapped. Its worker owns the sole handle.
        unsafe {
            FSEventStreamStop(self.0);
            FSEventStreamInvalidate(self.0);
            FSEventStreamRelease(self.0);
        }
    }
}

struct StreamContext {
    queue: Arc<FsEventQueue>,
    root: PathBuf,
}

unsafe extern "C" fn release_context(info: *const c_void) {
    // SAFETY: CoreServices releases the Box supplied at Create once, after callbacks end.
    unsafe { drop(Box::from_raw(info.cast_mut().cast::<StreamContext>())) };
}

unsafe extern "C" fn receive(
    _: *const c_void,
    info: *mut c_void,
    count: usize,
    paths: *mut c_void,
    flags: *const u32,
    _: *const u64,
) {
    // SAFETY: CoreServices keeps the stream context alive throughout this call.
    let context = unsafe { &*info.cast::<StreamContext>() };
    for i in 0..count {
        // SAFETY: Without UseCFTypes the callback receives count NUL-terminated
        // filesystem names (char **) and a matching array of flags.
        let (name, flags) = unsafe {
            (
                CStr::from_ptr(*paths.cast::<*const c_char>().add(i)),
                *flags.add(i),
            )
        };
        context.record(Path::new(OsStr::from_bytes(name.to_bytes())), flags);
    }
}

impl StreamContext {
    fn record(&self, path: &Path, flags: u32) {
        if flags & RESCAN != 0 {
            // Dropped-event notices can name "/" even for a single-root stream.
            let scope = if path.starts_with(&self.root) {
                path
            } else {
                &self.root
            };
            self.queue.push(FsEvent::Rescan(Some(scope.to_owned())));
        } else if flags & HISTORY_DONE == 0 {
            self.queue.push(FsEvent::Path {
                path: path.to_owned(),
                created: flags & ITEM_CREATED != 0,
            });
        }
    }
}

// CoreServices/FSEvents.h
const NO_DEFER: u32 = 0x02;
const WATCH_ROOT: u32 = 0x04;
const FILE_EVENTS: u32 = 0x10;
const MUST_SCAN_SUBDIRS: u32 = 0x01;
const USER_DROPPED: u32 = 0x02;
const KERNEL_DROPPED: u32 = 0x04;
const IDS_WRAPPED: u32 = 0x08;
const HISTORY_DONE: u32 = 0x10;
const ROOT_CHANGED: u32 = 0x20;
const MOUNT: u32 = 0x40;
const UNMOUNT: u32 = 0x80;
const ITEM_CREATED: u32 = 0x100;
const RESCAN: u32 = MUST_SCAN_SUBDIRS
    | USER_DROPPED
    | KERNEL_DROPPED
    | IDS_WRAPPED
    | ROOT_CHANGED
    | MOUNT
    | UNMOUNT;

#[repr(C)]
struct FSEventStreamContext {
    version: isize,
    info: *mut c_void,
    retain: Option<unsafe extern "C" fn(*const c_void) -> *const c_void>,
    release: Option<unsafe extern "C" fn(*const c_void)>,
    copy_description: Option<unsafe extern "C" fn(*const c_void) -> *const c_void>,
}

#[link(name = "CoreServices", kind = "framework")]
unsafe extern "C" {
    fn FSEventStreamCreate(
        allocator: *const c_void,
        callback: unsafe extern "C" fn(
            *const c_void,
            *mut c_void,
            usize,
            *mut c_void,
            *const u32,
            *const u64,
        ),
        context: *mut FSEventStreamContext,
        paths: *const c_void,
        since: u64,
        latency: f64,
        flags: u32,
    ) -> *mut c_void;
    fn FSEventStreamSetDispatchQueue(stream: *mut c_void, queue: *mut c_void);
    fn FSEventStreamStart(stream: *mut c_void) -> u8;
    fn FSEventStreamStop(stream: *mut c_void);
    fn FSEventStreamInvalidate(stream: *mut c_void);
    fn FSEventStreamRelease(stream: *mut c_void);
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFTypeArrayCallBacks: c_void;
    fn CFStringCreateWithFileSystemRepresentation(
        allocator: *const c_void,
        name: *const c_char,
    ) -> *const c_void;
    fn CFArrayCreate(
        allocator: *const c_void,
        values: *const *const c_void,
        count: isize,
        callbacks: *const c_void,
    ) -> *const c_void;
    fn CFRelease(value: *const c_void);
}

unsafe extern "C" {
    fn dispatch_queue_create(label: *const c_char, attributes: *const c_void) -> *mut c_void;
    fn dispatch_release(queue: *mut c_void);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_root_is_not_a_started_stream() {
        let dir = tempfile::tempdir().unwrap();
        let mut watcher = MacOsFsEvents::new(Arc::default()).unwrap();
        let path = dir.path().join("missing");
        assert!(watcher.watch_root(&path).unwrap_err().contains("missing"));
        assert!(watcher.streams.is_empty());
    }

    #[test]
    fn dropped_and_moved_events_stay_under_the_stream_root() {
        let context = StreamContext {
            root: "/repo".into(),
            queue: Arc::default(),
        };
        context.record(Path::new("/"), HISTORY_DONE);
        context.record(Path::new("/"), KERNEL_DROPPED | MUST_SCAN_SUBDIRS);
        context.record(Path::new("/moved"), ROOT_CHANGED);
        context.record(Path::new("/repo/child"), MUST_SCAN_SUBDIRS);
        let batch = context.queue.wait().unwrap();
        let scopes: Vec<_> = batch
            .events
            .into_iter()
            .map(|event| match event {
                FsEvent::Rescan(Some(path)) => path,
                other => panic!("unexpected {other:?}"),
            })
            .collect();
        assert_eq!(
            scopes,
            [
                Path::new("/repo"),
                Path::new("/repo"),
                Path::new("/repo/child")
            ]
        );
    }
}
