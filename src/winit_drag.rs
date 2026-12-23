//! Files dragged out of a winit window into other apps (`FrameOutput::files_dragged_out`), which
//! winit has no call for: with OLE on Windows and an AppKit dragging session on macOS. Elsewhere
//! nothing is dragged (on Linux, Fabric GTK's window does it).

use std::path::PathBuf;
use winit::window::Window;

/// Starts dragging `files` (in one folder: Windows drags those beside the first) out of `window`,
/// the button still held, to be copied where they're let go. Whether it started. On Windows it
/// returns once they're let go. The button's release goes to the system either way: call
/// `WinitInput::let_go` after.
pub fn drag_files(window: &Window, files: &[PathBuf]) -> bool {
    let files: Vec<&PathBuf> = files.iter().filter(|f| f.is_absolute()).collect();
    !files.is_empty() && platform::drag(window, &files)
}

#[cfg(windows)]
mod platform {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::path::PathBuf;
    use windows_sys::Win32::System::Ole::{DROPEFFECT_COPY, OleInitialize, OleUninitialize};
    use windows_sys::Win32::UI::Shell::Common::ITEMIDLIST;
    use windows_sys::Win32::UI::Shell::{ILCreateFromPathW, ILFindLastID, ILFree, SHBindToParent, SHDoDragDrop};
    use windows_sys::core::{GUID, HRESULT};
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

    const IID_ISHELLFOLDER: GUID = GUID::from_u128(0x000214e6_0000_0000_c000_000000000046);
    const IID_IDATAOBJECT: GUID = GUID::from_u128(0x0000010e_0000_0000_c000_000000000046);

    /// `IShellFolder`'s functions, in their order, as far as the one called.
    #[repr(C)]
    struct ShellFolder {
        query_interface: usize,
        add_ref: usize,
        release: unsafe extern "system" fn(*mut c_void) -> u32,
        /// `ParseDisplayName` to `GetAttributesOf`.
        between: [usize; 7],
        get_ui_object_of: unsafe extern "system" fn(*mut c_void, *mut c_void, u32, *const *const ITEMIDLIST, *const GUID, *const u32, *mut *mut c_void) -> HRESULT,
    }

    /// Lets go of COM object `object` (`IUnknown::Release`, third in every one).
    unsafe fn release(object: *mut c_void) {
        // SAFETY: the caller gives a live COM object, whose first field points to its functions.
        unsafe { ((**object.cast::<*const ShellFolder>()).release)(object) };
    }

    pub fn drag(window: &winit::window::Window, files: &[&PathBuf]) -> bool {
        let Ok(handle) = window.window_handle() else { return false };
        let RawWindowHandle::Win32(h) = handle.as_raw() else { return false };
        let parent = files[0].parent();
        // SAFETY: called on the window's thread, as winit's calls are. Each item list is freed and
        // each COM object let go once, after its last use; the children point into those lists.
        unsafe {
            let ole = OleInitialize(std::ptr::null()) >= 0;
            let lists: Vec<*mut ITEMIDLIST> = files
                .iter()
                .filter(|f| f.parent() == parent)
                .map(|f| {
                    // (The shell reads no path with `/` in it, nor a verbatim one)
                    let plain: Vec<u16> = f.as_os_str().encode_wide().map(|c| if c == u16::from(b'/') { u16::from(b'\\') } else { c }).collect();
                    let verbatim: Vec<u16> = r"\\?\".encode_utf16().collect();
                    let drive = plain.get(5) == Some(&u16::from(b':'));
                    let mut wide = if drive { plain.strip_prefix(verbatim.as_slice()).unwrap_or(&plain).to_vec() } else { plain };
                    wide.push(0);
                    ILCreateFromPathW(wide.as_ptr())
                })
                .filter(|l| !l.is_null())
                .collect();
            let mut started = false;
            let mut folder: *mut c_void = std::ptr::null_mut();
            if let Some(first) = lists.first()
                && SHBindToParent(*first, &IID_ISHELLFOLDER, &mut folder, std::ptr::null_mut()) >= 0
                && !folder.is_null()
            {
                let children: Vec<*const ITEMIDLIST> = lists.iter().map(|l| ILFindLastID(*l).cast_const()).collect();
                let mut data: *mut c_void = std::ptr::null_mut();
                let functions = *folder.cast::<*const ShellFolder>();
                let made = ((*functions).get_ui_object_of)(folder, h.hwnd.get() as *mut c_void, children.len() as u32, children.as_ptr(), &IID_IDATAOBJECT, std::ptr::null(), &mut data);
                if made >= 0 && !data.is_null() {
                    let mut effect = 0;
                    started = SHDoDragDrop(h.hwnd.get() as _, data.cast(), std::ptr::null_mut(), DROPEFFECT_COPY, &mut effect) >= 0;
                    release(data);
                }
                release(folder);
            }
            for list in lists {
                ILFree(list);
            }
            if ole {
                OleUninitialize();
            }
            started
        }
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use objc2::declare::ClassBuilder;
    use objc2::encode::{Encode, Encoding};
    use objc2::runtime::{AnyClass, AnyObject, Bool, Sel};
    use objc2::{class, msg_send, sel};
    use std::os::unix::ffi::OsStrExt;
    use std::path::PathBuf;
    use std::sync::OnceLock;
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

    #[repr(C)]
    #[derive(Copy, Clone)]
    struct Point {
        x: f64,
        y: f64,
    }

    // SAFETY: laid out as `CGPoint`.
    unsafe impl Encode for Point {
        const ENCODING: Encoding = Encoding::Struct("CGPoint", &[f64::ENCODING, f64::ENCODING]);
    }

    #[repr(C)]
    #[derive(Copy, Clone)]
    struct Size {
        width: f64,
        height: f64,
    }

    // SAFETY: laid out as `CGSize`.
    unsafe impl Encode for Size {
        const ENCODING: Encoding = Encoding::Struct("CGSize", &[f64::ENCODING, f64::ENCODING]);
    }

    #[repr(C)]
    #[derive(Copy, Clone)]
    struct Frame {
        origin: Point,
        size: Size,
    }

    // SAFETY: laid out as `CGRect`.
    unsafe impl Encode for Frame {
        const ENCODING: Encoding = Encoding::Struct("CGRect", &[Point::ENCODING, Size::ENCODING]);
    }

    const LEFT_MOUSE_DRAGGED: usize = 6;
    const OPERATION_COPY: usize = 1;
    /// How big a file's icon is drawn following the pointer, in points.
    const ICON: f64 = 48.0;

    /// What a dragging session asks: the files are copied, never moved, wherever they're let go.
    extern "C" fn operation(_: &AnyObject, _: Sel, _session: *mut AnyObject, _context: isize) -> usize {
        OPERATION_COPY
    }

    /// The class of the session's source (`NSDraggingSource`), made once.
    fn source_class() -> Option<&'static AnyClass> {
        static CLASS: OnceLock<Option<&'static AnyClass>> = OnceLock::new();
        *CLASS.get_or_init(|| {
            let mut builder = ClassBuilder::new("FabricFileDragSource", class!(NSObject))?;
            // SAFETY: the function has the selector's arguments and result.
            unsafe {
                builder.add_method(sel!(draggingSession:sourceOperationMaskForDraggingContext:), operation as extern "C" fn(_, _, _, _) -> _);
            }
            Some(builder.register())
        })
    }

    pub fn drag(window: &winit::window::Window, files: &[&PathBuf]) -> bool {
        let Ok(handle) = window.window_handle() else { return false };
        let RawWindowHandle::AppKit(h) = handle.as_raw() else { return false };
        let Some(class) = source_class() else { return false };
        let view = h.ns_view.as_ptr().cast::<AnyObject>();
        // SAFETY: the view is the window's live NSView, called on the main thread as winit's calls
        // are; each message is AppKit's, with its own argument and result types. What's allocated
        // here is autoreleased; the source is left alive, as the session keeps none of it.
        unsafe {
            let ns_window: *mut AnyObject = msg_send![view, window];
            if ns_window.is_null() {
                return false;
            }
            let at: Point = msg_send![ns_window, mouseLocationOutsideOfEventStream];
            let number: isize = msg_send![ns_window, windowNumber];
            let info: *mut AnyObject = msg_send![class!(NSProcessInfo), processInfo];
            let time: f64 = msg_send![info, systemUptime];
            let none: *mut AnyObject = std::ptr::null_mut();
            // (A session starts from a mouse event, and a frame runs after its own is gone)
            let event: *mut AnyObject = msg_send![
                class!(NSEvent),
                mouseEventWithType: LEFT_MOUSE_DRAGGED,
                location: at,
                modifierFlags: 0usize,
                timestamp: time,
                windowNumber: number,
                context: none,
                eventNumber: 0isize,
                clickCount: 1isize,
                pressure: 1.0f32
            ];
            if event.is_null() {
                return false;
            }
            let p: Point = msg_send![view, convertPoint: at, fromView: none];
            let workspace: *mut AnyObject = msg_send![class!(NSWorkspace), sharedWorkspace];
            let items: *mut AnyObject = msg_send![class!(NSMutableArray), array];
            for file in files {
                let mut path = file.as_os_str().as_bytes().to_vec();
                path.push(0);
                let path: *mut AnyObject = msg_send![class!(NSString), stringWithUTF8String: path.as_ptr().cast::<std::ffi::c_char>()];
                if path.is_null() {
                    continue;
                }
                let folder: Bool = Bool::new(file.is_dir());
                let url: *mut AnyObject = msg_send![class!(NSURL), fileURLWithPath: path, isDirectory: folder];
                let icon: *mut AnyObject = msg_send![workspace, iconForFile: path];
                let item: *mut AnyObject = msg_send![class!(NSDraggingItem), alloc];
                let item: *mut AnyObject = msg_send![item, initWithPasteboardWriter: url];
                if item.is_null() {
                    continue;
                }
                let item: *mut AnyObject = msg_send![item, autorelease];
                let frame = Frame { origin: Point { x: p.x - ICON / 2.0, y: p.y - ICON / 2.0 }, size: Size { width: ICON, height: ICON } };
                let _: () = msg_send![item, setDraggingFrame: frame, contents: icon];
                let _: () = msg_send![items, addObject: item];
            }
            let count: usize = msg_send![items, count];
            if count == 0 {
                return false;
            }
            let source: *mut AnyObject = msg_send![class, new];
            let session: *mut AnyObject = msg_send![view, beginDraggingSessionWithItems: items, event: event, source: source];
            !session.is_null()
        }
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod platform {
    pub fn drag(_window: &winit::window::Window, _files: &[&std::path::PathBuf]) -> bool {
        false
    }
}
