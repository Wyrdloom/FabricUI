#![cfg(target_os = "linux")]
//! The demo read as a screen reader reads it, over AT-SPI (the interface Orca uses), in a winit
//! window (`AccessKitWinit`) and a GTK one (`FabricArea::enable_screen_readers`): every widget
//! with its role, label, value and state, focus followed as Tab moves it, and buttons, check
//! boxes, sliders, fields, tabs, lists, trees and menus worked through the actions a screen reader
//! has. The unit tests check Fabric UI's tree and AccessKit's handlers (`access`, `access_bridge`)
//! without a bus; this checks that a screen reader gets them.
//!
//! Each check has buses of its own, so it touches nothing of the desktop's accessibility: a
//! session bus (its own `dbus-daemon`, where the check itself is `org.a11y.Bus`, saying
//! accessibility is on and where the accessibility bus is), and an accessibility bus (another
//! `dbus-daemon`, which starts the system's AT-SPI registry on it as the desktop's does). The demo
//! (`atspi-app`, this crate's) runs with those in its environment, on the checks' own headless display
//! (`fabric_ui_e2e::private_display`) with this computer's GPU, never the desktop's, and gets its keys from the
//! check. It needs `dbus-daemon` and AT-SPI's
//! registry (`at-spi2-core`), a display and a GPU, and fails without them.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::time::{Duration, Instant};
use zbus::blocking::Connection;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

/// How long anything asked for may take: a window and its GPU coming up on a loaded computer, the
/// registry starting.
const PATIENCE: Duration = Duration::from_secs(60);

/// AT-SPI's roles (`AtspiRole`) the checks look for.
mod role {
    pub const CHECK_BOX: u32 = 7;
    pub const COMBO_BOX: u32 = 11;
    pub const LABEL: u32 = 29;
    pub const LIST_ITEM: u32 = 32;
    pub const MENU_ITEM: u32 = 35;
    pub const PAGE_TAB: u32 = 37;
    pub const BUTTON: u32 = 43;
    pub const RADIO_BUTTON: u32 = 44;
    pub const SLIDER: u32 = 51;
    pub const SPIN_BUTTON: u32 = 52;
    pub const TOGGLE_BUTTON: u32 = 62;
    pub const ENTRY: u32 = 79;
    pub const HEADING: u32 = 83;
    pub const LINK: u32 = 88;
    pub const TREE_ITEM: u32 = 91;
    pub const CHECK_MENU_ITEM: u32 = 8;
    pub const STATIC: u32 = 116;
    /// Roles a screen reader announces as something to act on: each needs a label.
    pub const INTERACTIVE: [u32; 14] = [BUTTON, CHECK_BOX, RADIO_BUTTON, TOGGLE_BUTTON, SLIDER, SPIN_BUTTON, ENTRY, COMBO_BOX, PAGE_TAB, LIST_ITEM, TREE_ITEM, MENU_ITEM, CHECK_MENU_ITEM, LINK];
}

/// AT-SPI's states (`AtspiStateType`), as bits of a state set.
mod state {
    pub const CHECKED: u32 = 4;
    pub const FOCUSABLE: u32 = 11;
    pub const FOCUSED: u32 = 12;
    pub const SELECTED: u32 = 23;
}

/// Waits for `f` to give something, asking again until `PATIENCE` is up.
fn wait_for<T>(what: &str, mut f: impl FnMut() -> Option<T>) -> T {
    let until = Instant::now() + PATIENCE;
    loop {
        if let Some(t) = f() {
            return t;
        }
        assert!(Instant::now() < until, "never: {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// A `dbus-daemon` of the check's own, ended with it.
struct Daemon(Child);

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The session bus's `org.a11y.Bus`, as AT-SPI's bus launcher is on a desktop's: where the
/// accessibility bus is, and that accessibility is on.
struct A11yBus(String);

#[zbus::interface(name = "org.a11y.Bus")]
impl A11yBus {
    fn get_address(&self) -> String {
        self.0.clone()
    }
}

struct Status;

#[zbus::interface(name = "org.a11y.Status")]
impl Status {
    #[zbus(property)]
    fn is_enabled(&self) -> bool {
        true
    }
    #[zbus(property)]
    fn screen_reader_enabled(&self) -> bool {
        true
    }
}

/// A check's own buses (see the module), and its folder for their sockets, gone with it (after
/// the daemons, which are ended first).
struct Buses {
    session: String,
    a11y: String,
    _launcher: Connection,
    _daemons: [Daemon; 2],
    _dir: Folder,
}

/// A folder in the temporary folder, removed when dropped: when the check fails too, before
/// its buses are up.
struct Folder(PathBuf);

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A bus config for a `dbus-daemon` of `kind`, listening at `socket`, open to this user (as a
/// desktop's are), starting the services in `services`.
fn config(kind: &str, socket: &Path, services: Option<&str>) -> String {
    let services = services.map(|s| format!("<servicedir>{s}</servicedir>")).unwrap_or_default();
    format!(
        r#"<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN" "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig><type>{kind}</type><listen>unix:path={}</listen><auth>EXTERNAL</auth>{services}
<policy context="default"><allow send_destination="*" eavesdrop="true"/><allow eavesdrop="true"/><allow own="*"/></policy></busconfig>"#,
        socket.display()
    )
}

fn buses(name: &str) -> Buses {
    let folder = Folder(std::env::temp_dir().join(format!("fabric-ui-atspi-{name}-{}", std::process::id())));
    let dir = folder.0.clone();
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (session_socket, a11y_socket) = (dir.join("session"), dir.join("a11y"));
    let (session, a11y) = (format!("unix:path={}", session_socket.display()), format!("unix:path={}", a11y_socket.display()));
    let daemon = |kind: &str, socket: &Path, services: Option<&str>| {
        let conf = dir.join(format!("{kind}.conf"));
        std::fs::write(&conf, config(kind, socket, services)).unwrap();
        let mut c = Command::new("dbus-daemon");
        c.arg("--nofork").arg(format!("--config-file={}", conf.display()));
        // What the registry it starts finds: these buses, and no display whose accessibility bus it could take for
        // its own
        c.env("DBUS_SESSION_BUS_ADDRESS", &session).env("AT_SPI_BUS_ADDRESS", &a11y).env_remove("DISPLAY").env_remove("WAYLAND_DISPLAY");
        c.stdin(Stdio::null()).stdout(Stdio::null());
        Daemon(c.spawn().expect("dbus-daemon runs (D-Bus is installed)"))
    };
    let daemons = [daemon("session", &session_socket, None), daemon("accessibility", &a11y_socket, Some("/usr/share/dbus-1/accessibility-services"))];
    let connect = |address: &str| wait_for(&format!("the bus at {address}"), || zbus::blocking::connection::Builder::address(address).ok()?.build().ok());
    let launcher = connect(&session);
    launcher.object_server().at("/org/a11y/bus", A11yBus(a11y.clone())).unwrap();
    launcher.object_server().at("/org/a11y/bus", Status).unwrap();
    launcher.request_name("org.a11y.Bus").unwrap();
    // The registry, started on the accessibility bus by asking for it
    let reader = connect(&a11y);
    wait_for("AT-SPI's registry", || reader.call_method(Some("org.a11y.atspi.Registry"), "/org/a11y/atspi/accessible/root", Some("org.a11y.atspi.Accessible"), "GetChildren", &()).ok());
    Buses { session, a11y, _launcher: launcher, _daemons: daemons, _dir: folder }
}

/// An accessible object: its application's bus name and its path.
type At = (String, OwnedObjectPath);

/// What a screen reader reads of an accessible object.
#[derive(Clone, Debug)]
struct Node {
    at: At,
    role: u32,
    name: String,
    states: u64,
}

impl Node {
    fn has(&self, state: u32) -> bool {
        self.states & (1 << state) != 0
    }
}

/// A screen reader's side of AT-SPI.
struct Reader {
    bus: Connection,
}

impl Reader {
    fn call<B: serde::Serialize + zbus::zvariant::DynamicType, R: for<'d> serde::Deserialize<'d> + zbus::zvariant::Type>(&self, at: &At, iface: &str, method: &str, body: &B) -> zbus::Result<R> {
        let reply = self.bus.call_method(Some(at.0.as_str()), at.1.as_str(), Some(iface), method, body)?;
        reply.body().deserialize::<R>()
    }

    fn property(&self, at: &At, iface: &str, name: &str) -> zbus::Result<OwnedValue> {
        self.call(at, "org.freedesktop.DBus.Properties", "Get", &(iface, name))
    }

    fn children(&self, at: &At) -> Vec<At> {
        self.call(at, "org.a11y.atspi.Accessible", "GetChildren", &()).unwrap_or_default()
    }

    fn node(&self, at: &At) -> Option<Node> {
        let role = self.call(at, "org.a11y.atspi.Accessible", "GetRole", &()).ok()?;
        let name = self.property(at, "org.a11y.atspi.Accessible", "Name").ok().and_then(|v| String::try_from(v).ok()).unwrap_or_default();
        let s: Vec<u32> = self.call(at, "org.a11y.atspi.Accessible", "GetState", &()).ok()?;
        let states = u64::from(s.first().copied().unwrap_or(0)) | u64::from(s.get(1).copied().unwrap_or(0)) << 32;
        Some(Node { at: at.clone(), role, name, states })
    }

    /// Every object of `app`, from it down, as a screen reader walks them.
    fn walk(&self, app: &At) -> Vec<Node> {
        let mut out = Vec::new();
        let mut stack = vec![app.clone()];
        while let Some(at) = stack.pop() {
            if let Some(n) = self.node(&at) {
                out.push(n);
            }
            stack.extend(self.children(&at).into_iter().rev());
        }
        out
    }

    /// The application showing the demo (its heading), as the registry lists it.
    fn demo(&self) -> Option<At> {
        let root: At = ("org.a11y.atspi.Registry".into(), OwnedObjectPath::try_from("/org/a11y/atspi/accessible/root").unwrap());
        self.children(&root).into_iter().find(|app| self.walk(app).iter().any(|n| n.role == role::HEADING && n.name == "FabricUI demo"))
    }

    fn click(&self, n: &Node) {
        let done: bool = self.call(&n.at, "org.a11y.atspi.Action", "DoAction", &0i32).unwrap_or_else(|e| panic!("{} can't be clicked: {e}", n.name));
        assert!(done, "{} clicked", n.name);
    }

    fn focus(&self, n: &Node) {
        let done: bool = self.call(&n.at, "org.a11y.atspi.Component", "GrabFocus", &()).unwrap_or_else(|e| panic!("{} can't be focused: {e}", n.name));
        assert!(done, "{} focused", n.name);
    }

    fn value(&self, n: &Node) -> f64 {
        self.property(&n.at, "org.a11y.atspi.Value", "CurrentValue").ok().and_then(|v| f64::try_from(v).ok()).unwrap_or(f64::NAN)
    }

    fn set_value(&self, n: &Node, v: f64) {
        let () = self.call(&n.at, "org.freedesktop.DBus.Properties", "Set", &("org.a11y.atspi.Value", "CurrentValue", Value::F64(v))).unwrap_or_else(|e| panic!("{}'s value can't be set: {e}", n.name));
    }
}

/// The demo in `backend`'s window, bridged to the check's buses, asking for keys on its stdin.
struct Demo {
    child: Child,
    keys: ChildStdin,
}

impl Demo {
    fn key(&mut self, key: &str) {
        writeln!(self.keys, "{key}").and_then(|()| self.keys.flush()).expect("the demo is running");
    }
}

impl Drop for Demo {
    fn drop(&mut self) {
        let _ = writeln!(self.keys, "quit");
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The object of `role` named `name` (the first, in a screen reader's order), waiting until the
/// demo shows it.
fn find(r: &Reader, app: &At, role: u32, name: &str) -> Node {
    wait_for(&format!("{name} (role {role})"), || r.walk(app).into_iter().find(|n| n.role == role && n.name == name))
}

/// The object with keyboard focus, waiting until one has it other than `not`.
fn focused_other_than(r: &Reader, app: &At, not: Option<&str>) -> Node {
    wait_for(&format!("focus moving on from {not:?}"), || r.walk(app).into_iter().find(|n| n.has(state::FOCUSED) && Some(n.name.as_str()) != not))
}

/// The whole check, for the demo shown by `backend` (`winit` or `gtk`).
fn read_the_demo(backend: &str) {
    let buses = buses(backend);
    let mut child = Command::new(env!("CARGO_BIN_EXE_atspi-app"))
        .arg(backend)
        .env("DBUS_SESSION_BUS_ADDRESS", &buses.session)
        .env("AT_SPI_BUS_ADDRESS", &buses.a11y)
        // (GTK's own bridge, for its own widgets, would join the check's bus too: only the demo's is read)
        .env("NO_AT_BRIDGE", "1")
        // (On the checks' own display, never the desktop's, where it took focus and a click elsewhere took it back)
        .env("WAYLAND_DISPLAY", fabric_ui_e2e::private_display())
        .env("GDK_BACKEND", "wayland")
        .env_remove("DISPLAY")
        .stdin(Stdio::piped())
        .spawn()
        .expect("the demo starts");
    let keys = child.stdin.take().unwrap();
    let mut demo = Demo { child, keys };
    let r = Reader { bus: zbus::blocking::connection::Builder::address(buses.a11y.as_str()).unwrap().build().unwrap() };
    let app = wait_for("the demo in the registry", || r.demo());

    // Every widget a screen reader can act on says what it is, and every label its words (2026-12-10: labels were
    // read as nothing)
    let nodes = r.walk(&app);
    let unnamed: Vec<String> = nodes.iter().filter(|n| (role::INTERACTIVE.contains(&n.role) || n.role == role::LABEL) && n.name.trim().is_empty()).map(|n| format!("role {} at {}", n.role, n.at.1.as_str())).collect();
    assert!(unnamed.is_empty(), "{backend}: widgets without a label: {unnamed:?}");
    // Its roles, labels, values and states as the demo starts
    let widgets = r.find_all(&app);
    let clicker = widgets.get(role::BUTTON, "Click me");
    let enabled = widgets.get(role::CHECK_BOX, "Enabled");
    assert!(enabled.has(state::CHECKED), "{backend}: Enabled starts checked");
    let shadows = nodes.iter().find(|n| n.name == "Shadows").unwrap_or_else(|| panic!("{backend}: Shadows"));
    assert!(matches!(shadows.role, role::TOGGLE_BUTTON | role::CHECK_BOX) && !shadows.has(state::CHECKED), "{backend}: Shadows is a switch, off");
    assert!(widgets.get(role::RADIO_BUTTON, "Size").has(state::CHECKED), "{backend}: Size chosen");
    assert!(!widgets.get(role::RADIO_BUTTON, "Move").has(state::CHECKED), "{backend}: Move not");
    let strength = widgets.get(role::SLIDER, "Strength");
    assert_eq!(r.value(&strength), 4.0, "{backend}: Strength's value");
    widgets.get(role::COMBO_BOX, "Quality");
    let name = widgets.get(role::ENTRY, "Name (Unicode works: héllo, 日本)");
    assert!(widgets.get(role::PAGE_TAB, "Widgets").has(state::SELECTED), "{backend}: the Widgets tab shown");
    assert!(!widgets.get(role::PAGE_TAB, "Tree").has(state::SELECTED), "{backend}: the Tree tab not");

    // Buttons, check boxes and sliders worked through a screen reader's actions
    r.click(&clicker);
    wait_for(&format!("{backend}: the click counted"), || r.walk(&app).into_iter().find(|n| matches!(n.role, role::LABEL | role::STATIC) && n.name == "Clicked 1 times"));
    r.click(&enabled);
    wait_for(&format!("{backend}: Enabled unchecked"), || r.walk(&app).into_iter().find(|n| n.role == role::CHECK_BOX && n.name == "Enabled" && !n.has(state::CHECKED)));
    r.set_value(&strength, 7.0);
    wait_for(&format!("{backend}: Strength set"), || (r.value(&find(&r, &app, role::SLIDER, "Strength")) == 7.0).then_some(()));

    // Focus followed as it moves: to a field asked for, then on with Tab and back with Shift+Tab
    assert!(name.has(state::FOCUSABLE), "{backend}: the field takes focus");
    r.focus(&name);
    // (Asked for, focus moves in the demo's next frame: until then the window, or whatever had focus, still
    // reads as focused, so the field's own focus is what's waited for, not the first thing focused)
    wait_for(&format!("{backend}: the field asked for has focus"), || r.walk(&app).into_iter().find(|n| n.has(state::FOCUSED) && n.role == role::ENTRY && n.name == name.name));
    demo.key("tab");
    let next = focused_other_than(&r, &app, Some(&name.name));
    assert_eq!(next.name, "Notes…", "{backend}: Tab moves on to the next field");
    demo.key("back");
    let back = focused_other_than(&r, &app, Some("Notes…"));
    assert_eq!(back.name, name.name, "{backend}: Shift+Tab comes back");

    // Lists: the list's rows, chosen by a screen reader
    r.click(&widgets.get(role::PAGE_TAB, "Lists"));
    let row = wait_for(&format!("{backend}: the list's rows"), || r.walk(&app).into_iter().find(|n| n.role == role::LIST_ITEM && n.name.contains("file00001")));
    r.click(&row);
    wait_for(&format!("{backend}: a row chosen"), || r.walk(&app).into_iter().find(|n| n.role == role::LIST_ITEM && n.name == row.name && n.has(state::SELECTED)));

    // Trees: an open branch's leaves there to read, a shut one's not, and a branch chosen. (Whether a branch is open
    // goes to AccessKit, but its AT-SPI adapter gives no expanded state yet: read by what's under it)
    r.click(&find(&r, &app, role::PAGE_TAB, "Tree"));
    find(&r, &app, role::TREE_ITEM, "root");
    let trunk = find(&r, &app, role::TREE_ITEM, "trunk");
    let leaves = r.walk(&app).into_iter().filter(|n| n.role == role::TREE_ITEM && n.name.starts_with("leaf ")).count();
    assert_eq!(leaves, 3, "{backend}: the open root's three leaves, none of the shut branches'");
    r.click(&trunk);
    wait_for(&format!("{backend}: trunk chosen"), || r.walk(&app).into_iter().find(|n| n.role == role::TREE_ITEM && n.name == "trunk" && n.has(state::SELECTED)));

    // Menus: a menu bar's menu opened, its items there to read and choose
    r.click(&find(&r, &app, role::PAGE_TAB, "About"));
    r.click(&find(&r, &app, role::MENU_ITEM, "View"));
    find(&r, &app, role::CHECK_MENU_ITEM, "Word wrap");
    r.click(&find(&r, &app, role::MENU_ITEM, "File"));
    find(&r, &app, role::MENU_ITEM, "Rename…");
    drop(demo);
}

/// The objects of the demo as it is now, found by role and label.
struct Widgets(Vec<Node>);

impl Widgets {
    fn get(&self, role: u32, name: &str) -> Node {
        self.0.iter().find(|n| n.role == role && n.name == name).cloned().unwrap_or_else(|| panic!("no {name} (role {role}) in {:?}", self.0.iter().map(|n| (n.role, n.name.as_str())).collect::<Vec<_>>()))
    }
}

impl Reader {
    fn find_all(&self, app: &At) -> Widgets {
        Widgets(self.walk(app))
    }
}

#[test]
fn a_screen_reader_reads_and_works_the_demo_in_a_winit_window() {
    read_the_demo("winit");
}

#[test]
fn a_screen_reader_reads_and_works_the_demo_in_a_gtk_window() {
    read_the_demo("gtk");
}
