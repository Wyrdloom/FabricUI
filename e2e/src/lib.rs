//! Fabric UI's end-to-end tests, in `tests/`: what the unit tests check against stand-ins (the
//! software renderer for the GPU, in-memory fonts for the system's, Rust fakes for GTK's events
//! and for programs run), checked again against the real thing: wgpu on this computer's GPU,
//! GTK windows on its display, the system's fonts, PowerShell and git, and AT-SPI (the demo read
//! as a screen reader reads it, by `tests/atspi.rs`, from the crate's `atspi-app`).
//!
//! They need that environment and fail without it, never skip. Publish.ps1 runs them on a
//! developer's computer (`cargo test -p fabric_ui_e2e`); `cargo test` elsewhere and CI leave this
//! crate out, so the unit tests there need nothing outside the repository.

/// The Wayland display of the checks' own, where their windows open: a headless compositor (KWin's virtual one, or
/// Weston's headless one) started once for the test process, on a session bus of its own, and ended with it. Its
/// windows are never shown on the desktop and take no focus there, and nothing done on the desktop reaches them: a
/// GTK check failed when the person at the computer clicked another window as its window opened, 2026-12-11. A check
/// opening a window fails without one, never opens it on the desktop.
#[cfg(target_os = "linux")]
pub fn private_display() -> &'static str {
    // (With the shell watching for this process's end, which outlives it, so is never waited for)
    static DISPLAY: std::sync::OnceLock<(String, std::process::Child)> = std::sync::OnceLock::new();
    let (name, _) = DISPLAY.get_or_init(|| {
        let name = format!("fabric-e2e-{}", std::process::id());
        let runtime = std::env::var_os("XDG_RUNTIME_DIR").map(std::path::PathBuf::from).expect("XDG_RUNTIME_DIR, where a Wayland display's socket goes");
        let found = |program: &str| std::env::var_os("PATH").is_some_and(|paths| std::env::split_paths(&paths).any(|p| p.join(program).is_file()));
        let compositor = if found("kwin_wayland") {
            format!("kwin_wayland --virtual --socket {name} --width 1280 --height 800 --no-lockscreen --no-global-shortcuts")
        } else if found("weston") {
            format!("weston --backend=headless --socket={name} --width=1280 --height=800")
        } else {
            panic!("A check opening a window needs a headless Wayland compositor of its own, so nothing shows on the desktop: install KWin (kwin_wayland) or Weston (weston).");
        };
        // (Ended once this process is: a watcher in a process group of its own ends the whole group, the compositor
        // and its bus included, when the process is gone; ending only the bus's launcher left the compositor running)
        let watched = format!("dbus-run-session -- {compositor} >/dev/null 2>&1 & while kill -0 {pid} 2>/dev/null; do sleep 1; done; kill 0", pid = std::process::id());
        use std::os::unix::process::CommandExt;
        let watcher = std::process::Command::new("sh")
            .args(["-c", &watched])
            .process_group(0)
            .env_remove("WAYLAND_DISPLAY")
            .env_remove("DISPLAY")
            // (Its windows are the checks' own, so a check may move its pointer: `Pointer`)
            .env("KWIN_WAYLAND_NO_PERMISSION_CHECKS", "1")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("sh, to start the checks' compositor");
        let socket = runtime.join(&name);
        let until = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while !socket.exists() {
            assert!(std::time::Instant::now() < until, "the checks' compositor never made its display {}", socket.display());
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        (name, watcher)
    });
    name
}

/// Starts GTK for a check in real GTK windows, with GTK's own input method
/// (`gtk-im-context-simple`) for the area's text fields, whatever this computer's is: one that
/// answers on a later turn of the main loop (IBus, Fcitx, chosen by `GTK_IM_MODULE` or GTK's
/// settings) would type a key the check sends after the check has looked for it.
///
/// Its windows open on the checks' own display (`private_display`). Call it first in a check that has its test
/// binary to itself, before anything starts a thread: it sets the process's environment.
#[cfg(target_os = "linux")]
pub fn start_gtk() {
    let display = private_display();
    // SAFETY: the check's own process, one test in it, and nothing started yet that reads the
    // environment on another thread
    unsafe {
        std::env::set_var("GTK_IM_MODULE", "gtk-im-context-simple");
        // (Its windows on the checks' own display, never the desktop's)
        std::env::set_var("WAYLAND_DISPLAY", display);
        std::env::set_var("GDK_BACKEND", "wayland");
        std::env::remove_var("DISPLAY");
    }
    fabric_gtk::gtk::init().expect("GTK starts (a display)");
}

/// The pointer of the checks' own display (`private_display`), moved as a mouse moves it: the compositor sends it to
/// the window under it, and GTK finds the widget there, which an event made and handed to a widget skips. Nothing done
/// with it reaches the desktop's. Only KWin lets a program move one, so a check using it fails on Weston.
#[cfg(target_os = "linux")]
pub struct Pointer {
    connection: wayland_client::Connection,
    queue: wayland_client::EventQueue<Globals>,
    globals: Globals,
    input: wayland_protocols_plasma::fake_input::client::org_kde_kwin_fake_input::OrgKdeKwinFakeInput,
}

/// What the display offers: nothing it says is needed once the fake input is found.
#[cfg(target_os = "linux")]
struct Globals;

#[cfg(target_os = "linux")]
mod pointer {
    use super::{Globals, Pointer, private_display};
    use wayland_client::globals::{GlobalListContents, registry_queue_init};
    use wayland_client::protocol::wl_registry::{self, WlRegistry};
    use wayland_client::{Connection, Dispatch, QueueHandle};
    use wayland_protocols_plasma::fake_input::client::org_kde_kwin_fake_input::{self, OrgKdeKwinFakeInput};

    impl Dispatch<WlRegistry, GlobalListContents> for Globals {
        fn event(_: &mut Globals, _: &WlRegistry, _: wl_registry::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Globals>) {}
    }

    impl Dispatch<OrgKdeKwinFakeInput, ()> for Globals {
        fn event(_: &mut Globals, _: &OrgKdeKwinFakeInput, _: org_kde_kwin_fake_input::Event, _: &(), _: &Connection, _: &QueueHandle<Globals>) {}
    }

    impl Pointer {
        /// The display's pointer, which KWin makes as this asks for it. Windows are given it only then, so make it
        /// before opening any.
        pub fn new() -> Pointer {
            let runtime = std::env::var_os("XDG_RUNTIME_DIR").expect("XDG_RUNTIME_DIR, where a Wayland display's socket is");
            let socket = std::os::unix::net::UnixStream::connect(std::path::Path::new(&runtime).join(private_display())).expect("the checks' display");
            let connection = Connection::from_socket(socket).expect("a Wayland connection");
            let (list, mut queue) = registry_queue_init::<Globals>(&connection).expect("what the display offers");
            let input: OrgKdeKwinFakeInput = list.bind(&queue.handle(), 2..=4, ()).expect("KWin's fake input, to move the checks' own pointer: install KWin (kwin_wayland)");
            input.authenticate("Fabric UI's checks".into(), "Moving the checks' own pointer".into());
            let mut globals = Globals;
            queue.roundtrip(&mut globals).expect("the display answers");
            Pointer { connection, queue, globals, input }
        }

        /// The pointer moved by `(x, y)`, the display having taken it once this returns.
        pub fn move_by(&mut self, x: f64, y: f64) {
            self.input.pointer_motion(x, y);
            self.connection.flush().expect("the display takes it");
            self.queue.roundtrip(&mut self.globals).expect("the display answers");
        }

        /// The first button pressed (`down`) or let go where the pointer is.
        pub fn button(&mut self, down: bool) {
            // (`BTN_LEFT`)
            self.input.button(0x110, u32::from(down));
            self.connection.flush().expect("the display takes it");
            self.queue.roundtrip(&mut self.globals).expect("the display answers");
        }
    }

    impl Default for Pointer {
        fn default() -> Pointer {
            Pointer::new()
        }
    }
}
