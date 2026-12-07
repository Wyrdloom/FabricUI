//! A Wayland subsurface of a GTK window's surface, for an area to present its frames on with the
//! GPU (see `present`). It speaks to libwayland-client and GDK through their C functions, found
//! with `dlsym` in the process (GDK's Wayland backend has them loaded), so nothing links to them
//! and a GDK without Wayland, or another backend, simply has none.
//!
//! Only the core protocol is used: `wl_compositor` (GDK's), `wl_subcompositor` (bound here),
//! `wl_surface`, `wl_subsurface`, `wl_region` and `wl_callback`. Everything is on the GTK thread.
//! The frame callbacks are on the display's default queue, so GDK's own dispatch delivers them.

use gtk::glib::translate::ToGlibPtr;
use gtk::{gdk, prelude::*};
use std::cell::OnceCell;
use std::ffi::{CStr, c_char, c_int, c_void};
use std::rc::Rc;

/// A `wl_proxy`.
#[repr(C)]
pub struct Proxy {
    _private: [u8; 0],
}

/// The start of a `wl_interface`: only its name is read here.
#[repr(C)]
struct Interface {
    name: *const c_char,
}

/// `wl_proxy_marshal_flags`: sends request `opcode` on a proxy, making a new one of `interface`
/// when the request has a `new_id` (passed as null).
type MarshalFlags = unsafe extern "C" fn(*mut Proxy, u32, *const Interface, u32, u32, ...) -> *mut Proxy;
/// `WL_MARSHAL_FLAG_DESTROY`: the proxy is destroyed with the request.
const DESTROY: u32 = 1;

/// libwayland-client's and GDK's functions used here.
struct Lib {
    marshal_flags: MarshalFlags,
    add_listener: unsafe extern "C" fn(*mut Proxy, *const c_void, *mut c_void) -> c_int,
    proxy_destroy: unsafe extern "C" fn(*mut Proxy),
    get_version: unsafe extern "C" fn(*mut Proxy) -> u32,
    create_wrapper: unsafe extern "C" fn(*mut c_void) -> *mut c_void,
    wrapper_destroy: unsafe extern "C" fn(*mut c_void),
    set_queue: unsafe extern "C" fn(*mut Proxy, *mut c_void),
    create_queue: unsafe extern "C" fn(*mut c_void) -> *mut c_void,
    roundtrip_queue: unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_int,
    flush: unsafe extern "C" fn(*mut c_void) -> c_int,
    registry: *const Interface,
    subcompositor: *const Interface,
    surface: *const Interface,
    subsurface: *const Interface,
    region: *const Interface,
    callback: *const Interface,
    gdk_wl_display: unsafe extern "C" fn(*mut c_void) -> *mut c_void,
    gdk_wl_compositor: unsafe extern "C" fn(*mut c_void) -> *mut Proxy,
    gdk_wl_surface: unsafe extern "C" fn(*mut c_void) -> *mut Proxy,
}

unsafe extern "C" {
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
}

/// A symbol loaded in the process (glibc's `RTLD_DEFAULT` is null), or None.
fn symbol(name: &CStr) -> Option<*mut c_void> {
    // SAFETY: dlsym only looks the name up.
    let p = unsafe { dlsym(std::ptr::null_mut(), name.as_ptr()) };
    (!p.is_null()).then_some(p)
}

/// A C function's address as the function pointer type `F`.
///
/// # Safety
/// `F` is a function pointer type that is the function's signature.
unsafe fn function<F: Copy>(p: *mut c_void) -> F {
    debug_assert_eq!(size_of::<F>(), size_of::<*mut c_void>());
    // SAFETY: as the caller says, `F` is a pointer to that function
    unsafe { std::mem::transmute_copy::<*mut c_void, F>(&p) }
}

impl Lib {
    fn load() -> Option<Lib> {
        macro_rules! func {
            ($name:literal) => {
                // SAFETY: each is the C function of that name, with the signature its field gives
                unsafe { function(symbol($name)?) }
            };
        }
        let data = |name: &CStr| symbol(name).map(|p| p as *const Interface);
        Some(Lib {
            marshal_flags: func!(c"wl_proxy_marshal_flags"),
            add_listener: func!(c"wl_proxy_add_listener"),
            proxy_destroy: func!(c"wl_proxy_destroy"),
            get_version: func!(c"wl_proxy_get_version"),
            create_wrapper: func!(c"wl_proxy_create_wrapper"),
            wrapper_destroy: func!(c"wl_proxy_wrapper_destroy"),
            set_queue: func!(c"wl_proxy_set_queue"),
            create_queue: func!(c"wl_display_create_queue"),
            roundtrip_queue: func!(c"wl_display_roundtrip_queue"),
            flush: func!(c"wl_display_flush"),
            registry: data(c"wl_registry_interface")?,
            subcompositor: data(c"wl_subcompositor_interface")?,
            surface: data(c"wl_surface_interface")?,
            subsurface: data(c"wl_subsurface_interface")?,
            region: data(c"wl_region_interface")?,
            callback: data(c"wl_callback_interface")?,
            gdk_wl_display: func!(c"gdk_wayland_display_get_wl_display"),
            gdk_wl_compositor: func!(c"gdk_wayland_display_get_wl_compositor"),
            gdk_wl_surface: func!(c"gdk_wayland_window_get_wl_surface"),
        })
    }
}

/// A Wayland display GDK has open, with what subsurfaces are made with.
pub struct Wayland {
    lib: Lib,
    /// The `wl_display`.
    display: *mut c_void,
    /// GDK's `wl_compositor`.
    compositor: *mut Proxy,
    /// Bound here, on a queue of its own (it has no events).
    subcompositor: *mut Proxy,
    /// The GDK display it's of.
    gdk_display: *mut gdk::ffi::GdkDisplay,
}

thread_local! {
    /// The default display's, once looked for (None: not Wayland, or no subcompositor).
    static WAYLAND: OnceCell<Option<Rc<Wayland>>> = const { OnceCell::new() };
}

#[repr(C)]
struct RegistryListener {
    global: unsafe extern "C" fn(*mut c_void, *mut Proxy, u32, *const c_char, u32),
    global_remove: unsafe extern "C" fn(*mut c_void, *mut Proxy, u32),
}

/// The subcompositor's global, as the registry lists it: (name, version).
type Found = Option<(u32, u32)>;

unsafe extern "C" fn global(data: *mut c_void, _: *mut Proxy, name: u32, interface: *const c_char, version: u32) {
    // SAFETY: libwayland passes the interface's name, and `data` is the `Found` given with the listener
    if !interface.is_null() && unsafe { CStr::from_ptr(interface) } == c"wl_subcompositor" {
        unsafe { *(data as *mut Found) = Some((name, version)) };
    }
}

unsafe extern "C" fn global_remove(_: *mut c_void, _: *mut Proxy, _: u32) {}

static REGISTRY_LISTENER: RegistryListener = RegistryListener { global, global_remove };

impl Wayland {
    /// The Wayland display `display` is, when it's GDK's default display on Wayland, with a
    /// subcompositor.
    pub fn of(display: &gdk::Display) -> Option<Rc<Wayland>> {
        let ptr: *mut gdk::ffi::GdkDisplay = display.to_glib_none().0;
        let wl = WAYLAND.with(|w| w.get_or_init(|| Wayland::open(display).map(Rc::new)).clone())?;
        (wl.gdk_display == ptr).then_some(wl)
    }

    fn open(display: &gdk::Display) -> Option<Wayland> {
        if display.type_().name() != "GdkWaylandDisplay" {
            return None;
        }
        let lib = Lib::load()?;
        let gdk_display: *mut gdk::ffi::GdkDisplay = display.to_glib_none().0;
        // SAFETY: `display` is a GdkWaylandDisplay, so these are its wl_display and wl_compositor
        let (wl_display, compositor) = unsafe { ((lib.gdk_wl_display)(gdk_display.cast()), (lib.gdk_wl_compositor)(gdk_display.cast())) };
        if wl_display.is_null() || compositor.is_null() {
            return None;
        }
        // The registry on a queue of its own, so its events (and the roundtrip) are only ours
        // SAFETY: the functions are libwayland's, called as its documentation says, on its display
        let subcompositor = unsafe {
            let queue = (lib.create_queue)(wl_display);
            let wrapper = (lib.create_wrapper)(wl_display);
            (lib.set_queue)(wrapper.cast(), queue);
            let registry = (lib.marshal_flags)(wrapper.cast(), 1, lib.registry, 1, 0, std::ptr::null_mut::<c_void>());
            (lib.wrapper_destroy)(wrapper);
            let mut found: Found = None;
            (lib.add_listener)(registry, (&raw const REGISTRY_LISTENER).cast(), (&raw mut found).cast());
            (lib.roundtrip_queue)(wl_display, queue);
            let bound = found.map(|(name, version)| {
                let iface = &*lib.subcompositor;
                (lib.marshal_flags)(registry, 0, lib.subcompositor, version.min(1), 0, name, iface.name, version.min(1), std::ptr::null_mut::<c_void>())
            });
            // (wl_registry has no destroy request)
            (lib.proxy_destroy)(registry);
            // (The queue is kept: the subcompositor is on it)
            bound?
        };
        if subcompositor.is_null() {
            return None;
        }
        Some(Wayland { lib, display: wl_display, compositor, subcompositor, gdk_display })
    }

    /// The `wl_display`, for wgpu.
    pub fn display(&self) -> *mut c_void {
        self.display
    }

    /// The `wl_surface` of a GDK window of this display: None until GDK shows it, and for
    /// windows that have none (offscreen ones, child windows).
    pub fn surface_of(&self, window: &gdk::Window) -> Option<*mut Proxy> {
        if window.type_().name() != "GdkWaylandWindow" {
            return None;
        }
        let ptr: *mut gdk::ffi::GdkWindow = window.to_glib_none().0;
        // SAFETY: a GdkWaylandWindow's surface (null when it has none)
        let s = unsafe { (self.lib.gdk_wl_surface)(ptr.cast()) };
        (!s.is_null()).then_some(s)
    }

    /// Sends what's waiting to the compositor.
    pub fn flush(&self) {
        // SAFETY: GDK's display
        unsafe { (self.lib.flush)(self.display) };
    }

    fn version(&self, p: *mut Proxy) -> u32 {
        // SAFETY: a live proxy
        unsafe { (self.lib.get_version)(p) }
    }
}

/// A surface placed below a window's own surface: what GTK draws over it shows above it, and
/// where GTK leaves the window clear it shows through. It takes no input (its input region is
/// empty), so GTK gets every event as before.
pub struct Subsurface {
    wl: Rc<Wayland>,
    surface: *mut Proxy,
    sub: *mut Proxy,
    parent: *mut Proxy,
    position: Option<(i32, i32)>,
    scale: i32,
}

/// A `wl_callback` listener.
#[repr(C)]
pub struct CallbackListener {
    pub done: unsafe extern "C" fn(*mut c_void, *mut Proxy, u32),
}

impl Subsurface {
    /// A new subsurface of `parent` (a window's `wl_surface`), in sync mode until told otherwise,
    /// placed directly below it.
    pub fn new(wl: &Rc<Wayland>, parent: *mut Proxy) -> Option<Subsurface> {
        let l = &wl.lib;
        let null = std::ptr::null_mut::<c_void>();
        // SAFETY: requests on live proxies with the arguments the protocol says
        unsafe {
            let surface = (l.marshal_flags)(wl.compositor, 0, l.surface, wl.version(wl.compositor), 0, null);
            if surface.is_null() {
                return None;
            }
            let sub = (l.marshal_flags)(wl.subcompositor, 1, l.subsurface, wl.version(wl.subcompositor), 0, null, surface, parent);
            if sub.is_null() {
                (l.marshal_flags)(surface, 0, std::ptr::null(), wl.version(surface), DESTROY);
                return None;
            }
            // Input goes through to the window above
            let region = (l.marshal_flags)(wl.compositor, 1, l.region, wl.version(wl.compositor), 0, null);
            if !region.is_null() {
                (l.marshal_flags)(surface, 5, std::ptr::null(), wl.version(surface), 0, region);
                (l.marshal_flags)(region, 0, std::ptr::null(), wl.version(region), DESTROY);
            }
            let s = Subsurface { wl: wl.clone(), surface, sub, parent, position: None, scale: 1 };
            s.place_below_parent();
            Some(s)
        }
    }

    /// The `wl_surface`, for wgpu.
    pub fn surface(&self) -> *mut Proxy {
        self.surface
    }

    /// The window surface it's a subsurface of.
    pub fn parent(&self) -> *mut Proxy {
        self.parent
    }

    fn request(&self, proxy: *mut Proxy, opcode: u32, args: impl FnOnce(MarshalFlags, *mut Proxy, u32, u32)) {
        args(self.wl.lib.marshal_flags, proxy, opcode, self.wl.version(proxy));
    }

    /// Where it is in the parent, in its points (applied when the parent next commits).
    pub fn set_position(&mut self, x: i32, y: i32) {
        if self.position == Some((x, y)) {
            return;
        }
        self.position = Some((x, y));
        // SAFETY: wl_subsurface.set_position(x, y)
        self.request(self.sub, 1, |f, p, op, v| unsafe {
            f(p, op, std::ptr::null(), v, 0, x, y);
        });
    }

    /// Directly below the parent, so above every subsurface placed below it before (applied
    /// when the parent next commits).
    pub fn place_below_parent(&self) {
        let parent = self.parent;
        // SAFETY: wl_subsurface.place_below(parent)
        self.request(self.sub, 3, |f, p, op, v| unsafe {
            f(p, op, std::ptr::null(), v, 0, parent);
        });
    }

    /// Its commits wait for the parent's (true) or show at once (false).
    pub fn set_sync(&self, sync: bool) {
        // SAFETY: wl_subsurface.set_sync / set_desync
        self.request(self.sub, if sync { 4 } else { 5 }, |f, p, op, v| unsafe {
            f(p, op, std::ptr::null(), v, 0);
        });
        self.wl.flush();
    }

    /// Its buffers are `scale` times its size in points (from its next commit).
    pub fn set_buffer_scale(&mut self, scale: i32) {
        if scale == self.scale || self.wl.version(self.surface) < 3 {
            return;
        }
        self.scale = scale;
        // SAFETY: wl_surface.set_buffer_scale(scale), since version 3
        self.request(self.surface, 8, |f, p, op, v| unsafe {
            f(p, op, std::ptr::null(), v, 0, scale);
        });
    }

    /// Asks the compositor to say when it's a good time to draw again, after its next commit
    /// shows: `listener` is called with `data` once, on GDK's dispatch. Returns the callback,
    /// for `destroy_callback` when it's not wanted any more.
    pub fn frame(&self, listener: &'static CallbackListener, data: *mut c_void) -> Option<*mut Proxy> {
        let l = &self.wl.lib;
        // SAFETY: wl_surface.frame(new callback), and its listener
        unsafe {
            let callback = (l.marshal_flags)(self.surface, 3, l.callback, self.wl.version(self.surface), 0, std::ptr::null_mut::<c_void>());
            if callback.is_null() {
                return None;
            }
            (l.add_listener)(callback, (listener as *const CallbackListener).cast(), data);
            Some(callback)
        }
    }

    /// Lets a frame callback go (its `done` came, or it's not wanted).
    pub fn destroy_callback(wl: &Wayland, callback: *mut Proxy) {
        // SAFETY: wl_callback has no destroy request: the proxy is only freed
        unsafe { (wl.lib.proxy_destroy)(callback) };
    }

    pub fn wayland(&self) -> &Rc<Wayland> {
        &self.wl
    }
}

impl Drop for Subsurface {
    fn drop(&mut self) {
        let l = &self.wl.lib;
        // SAFETY: wl_subsurface.destroy, then wl_surface.destroy: the surface is unmapped at once
        unsafe {
            (l.marshal_flags)(self.sub, 0, std::ptr::null(), self.wl.version(self.sub), DESTROY);
            (l.marshal_flags)(self.surface, 0, std::ptr::null(), self.wl.version(self.surface), DESTROY);
        }
        self.wl.flush();
    }
}
