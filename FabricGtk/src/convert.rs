//! GTK's input as Fabric UI's: keys, modifiers, scrolling, the input method's text and cursors;
//! and where a window is, as a screen reader's bridge gives it.
//! Plain functions over GDK's numbers (keyvals are X11 keysyms, modifier states are bit masks),
//! so they work and are tested without GTK or a display.

use fabric_ui::{CursorIcon, Ime, Key, Modifiers, Vec2, vec2};

/// GDK's modifier bits (`GdkModifierType`) that Fabric UI reads.
pub mod mask {
    pub const SHIFT: u32 = 1 << 0;
    pub const CONTROL: u32 = 1 << 2;
    /// Alt, on every usual layout.
    pub const MOD1: u32 = 1 << 3;
    /// The primary mouse button held.
    pub const BUTTON1: u32 = 1 << 8;
    /// The secondary mouse button held.
    pub const BUTTON3: u32 = 1 << 10;
}

/// The keyvals (X11 keysyms) of the keys that aren't characters.
pub mod keyval {
    pub const BACKSPACE: u32 = 0xff08;
    pub const TAB: u32 = 0xff09;
    pub const RETURN: u32 = 0xff0d;
    pub const ESCAPE: u32 = 0xff1b;
    pub const HOME: u32 = 0xff50;
    pub const LEFT: u32 = 0xff51;
    pub const UP: u32 = 0xff52;
    pub const RIGHT: u32 = 0xff53;
    pub const DOWN: u32 = 0xff54;
    pub const PAGE_UP: u32 = 0xff55;
    pub const PAGE_DOWN: u32 = 0xff56;
    pub const END: u32 = 0xff57;
    pub const INSERT: u32 = 0xff63;
    pub const MENU: u32 = 0xff67;
    /// Shift+Tab, as most layouts report it.
    pub const ISO_LEFT_TAB: u32 = 0xfe20;
    pub const DELETE: u32 = 0xffff;
    pub const KP_SPACE: u32 = 0xff80;
    pub const KP_TAB: u32 = 0xff89;
    pub const KP_ENTER: u32 = 0xff8d;
    pub const KP_HOME: u32 = 0xff95;
    pub const KP_LEFT: u32 = 0xff96;
    pub const KP_UP: u32 = 0xff97;
    pub const KP_RIGHT: u32 = 0xff98;
    pub const KP_DOWN: u32 = 0xff99;
    pub const KP_PAGE_UP: u32 = 0xff9a;
    pub const KP_PAGE_DOWN: u32 = 0xff9b;
    pub const KP_END: u32 = 0xff9c;
    pub const KP_INSERT: u32 = 0xff9e;
    pub const KP_DELETE: u32 = 0xff9f;
    pub const KP_ADD: u32 = 0xffab;
    pub const KP_SEPARATOR: u32 = 0xffac;
    pub const KP_SUBTRACT: u32 = 0xffad;
    pub const KP_DECIMAL: u32 = 0xffae;
    pub const KP_DIVIDE: u32 = 0xffaf;
    pub const KP_0: u32 = 0xffb0;
    pub const KP_9: u32 = 0xffb9;
    pub const KP_EQUAL: u32 = 0xffbd;
    pub const F1: u32 = 0xffbe;
    pub const F24: u32 = 0xffd5;
    pub const SHIFT_L: u32 = 0xffe1;
    pub const SHIFT_R: u32 = 0xffe2;
    pub const CONTROL_L: u32 = 0xffe3;
    pub const CONTROL_R: u32 = 0xffe4;
    pub const META_L: u32 = 0xffe7;
    pub const META_R: u32 = 0xffe8;
    pub const ALT_L: u32 = 0xffe9;
    pub const ALT_R: u32 = 0xffea;
}

/// The `Key` a keyval means in the user's layout, or None (a modifier, a dead key, a letter of
/// another script).
pub fn key_from_keyval(k: u32) -> Option<Key> {
    use keyval::*;
    Some(match k {
        LEFT | KP_LEFT => Key::Left,
        RIGHT | KP_RIGHT => Key::Right,
        UP | KP_UP => Key::Up,
        DOWN | KP_DOWN => Key::Down,
        HOME | KP_HOME => Key::Home,
        END | KP_END => Key::End,
        PAGE_UP | KP_PAGE_UP => Key::PageUp,
        PAGE_DOWN | KP_PAGE_DOWN => Key::PageDown,
        INSERT | KP_INSERT => Key::Insert,
        BACKSPACE => Key::Backspace,
        DELETE | KP_DELETE => Key::Delete,
        RETURN | KP_ENTER => Key::Enter,
        ESCAPE => Key::Escape,
        TAB | KP_TAB | ISO_LEFT_TAB => Key::Tab,
        KP_SPACE => Key::Space,
        MENU => Key::ContextMenu,
        KP_ADD => Key::Plus,
        KP_SUBTRACT => Key::Minus,
        KP_DIVIDE => Key::Slash,
        KP_DECIMAL => Key::Period,
        KP_SEPARATOR => Key::Comma,
        KP_EQUAL => Key::Equals,
        KP_0..=KP_9 => Key::from_char(char::from(b'0' + (k - KP_0) as u8))?,
        F1..=F24 => Key::function((k - F1 + 1) as u8)?,
        // Printable ASCII keyvals are their characters
        0x20..=0x7e => Key::from_char(char::from(k as u8))?,
        _ => return None,
    })
}

/// The `Key` where a key is on a US keyboard, from its hardware keycode (Linux's evdev code plus
/// 8, on X11 and Wayland alike), for keys whose character isn't one `Key` has: Ctrl+S on a
/// Russian layout types ы, and is still S.
pub fn key_from_keycode(keycode: u16) -> Option<Key> {
    // evdev's codes, from 2 (the 1 key) to 53 (the slash), in the US layout's places
    const ROWS: &[u8; 52] = b"1234567890-=\0\0qwertyuiop[]\0\0asdfghjkl;'`\0\\zxcvbnm,./";
    let i = (keycode as usize).checked_sub(8 + 2)?;
    let c = *ROWS.get(i)?;
    if c == 0 {
        return None;
    }
    Key::from_char(char::from(c))
}

/// The `Key` a key event is: its meaning in the layout, or, for a shortcut (`command`: see
/// `is_shortcut`),
/// where it is when that isn't a key `Key` has (as winit's adapter does): a character typed
/// with AltGr (€, @) is never taken for the letter key it's typed on.
pub fn key_of(keyval: u32, keycode: u16, command: bool) -> Option<Key> {
    if is_modifier(keyval) {
        return None;
    }
    key_from_keyval(keyval).or_else(|| if command { key_from_keycode(keycode) } else { None })
}

pub(crate) fn is_modifier(k: u32) -> bool {
    (keyval::SHIFT_L..=0xffee).contains(&k) || (0xfe01..=0xfe0f).contains(&k)
}

/// Fabric UI's modifiers from a GDK modifier state. Ctrl is the command key, as it is on Linux;
/// AltGr is its own modifier there (not Ctrl+Alt, as on Windows), so Ctrl+Alt stays a shortcut.
pub fn modifiers(state: u32) -> Modifiers {
    let ctrl = state & mask::CONTROL != 0;
    Modifiers { shift: state & mask::SHIFT != 0, command: ctrl, alt: state & mask::MOD1 != 0, ctrl }
}

/// Whether `k` is an Alt key's keyval (not AltGr's, which is ISO_Level3_Shift). Meta too: xkb's
/// Alt keys are Meta with Shift held (`<LALT>` is `[Alt_L, Meta_L]`), so Alt let go while Shift
/// is held comes as Meta.
pub(crate) fn is_alt(k: u32) -> bool {
    matches!(k, keyval::ALT_L | keyval::ALT_R | keyval::META_L | keyval::META_R)
}

/// Whether the modifiers held make keys shortcuts, which type nothing and never go to the input
/// method: Ctrl, or Alt (GDK's Mod1, never AltGr, which types characters), except on macOS,
/// where Option types characters.
pub fn is_shortcut(m: Modifiers) -> bool {
    m.command || (m.alt && !cfg!(target_os = "macos"))
}

/// Whether a key press is a paste shortcut: Ctrl+V or Ctrl+Shift+V (the terminal's), not
/// Ctrl+Alt+V. `state` is GDK's, from before the key.
pub fn is_paste(keyval: u32, keycode: u16, state: u32) -> bool {
    let m = modifiers(state_after_key(keyval, state, true));
    key_of(keyval, keycode, true).is_some_and(|k| fabric_ui::is_paste_shortcut(k, m))
}

/// Whether GDK's mouse button `button` is one Fabric UI uses: `Some(true)` for the primary (1),
/// `Some(false)` for the secondary (3).
pub fn used_button(button: u32) -> Option<bool> {
    match button {
        1 => Some(true),
        3 => Some(false),
        _ => None,
    }
}

/// The bit in GDK's state saying the primary (or the secondary) mouse button is held.
pub fn button_mask(primary: bool) -> u32 {
    if primary { mask::BUTTON1 } else { mask::BUTTON3 }
}

/// The modifier state after a key event. GDK gives the state from before it, so pressing Ctrl
/// isn't yet in its own event's state, and releasing it still is.
pub fn state_after_key(keyval: u32, state: u32, pressed: bool) -> u32 {
    use keyval::*;
    let bit = match keyval {
        SHIFT_L | SHIFT_R => mask::SHIFT,
        CONTROL_L | CONTROL_R => mask::CONTROL,
        ALT_L | ALT_R | META_L | META_R => mask::MOD1,
        _ => return state,
    };
    if pressed { state | bit } else { state & !bit }
}

/// A scroll event, as GDK reports it.
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum Scroll {
    /// A wheel's notch (without smooth scrolling).
    Up,
    Down,
    Left,
    Right,
    /// Smooth scrolling (a wheel's notch is 1, a touchpad's movement less): positive `dy` goes
    /// down the content, positive `dx` right.
    Smooth { dx: f64, dy: f64 },
}

/// Points a wheel's notch scrolls, as winit's adapter has it.
pub const POINTS_PER_NOTCH: f32 = 40.0;

/// The wheel movement for a scroll event, in Fabric UI's sense: positive y moves the content
/// down (scrolling up), positive x moves it right.
pub fn scroll_delta(s: Scroll) -> Vec2 {
    let notches = match s {
        Scroll::Up => vec2(0.0, 1.0),
        Scroll::Down => vec2(0.0, -1.0),
        Scroll::Left => vec2(1.0, 0.0),
        Scroll::Right => vec2(-1.0, 0.0),
        Scroll::Smooth { dx, dy } => vec2(-dx as f32, -dy as f32),
    };
    notches * POINTS_PER_NOTCH
}

/// The input method's text being composed, with its caret. GTK's caret is in characters already,
/// as Fabric UI's is (winit's is in bytes); it's kept inside the text. Empty text ends composing.
pub fn preedit(text: &str, cursor: i32) -> Ime {
    if text.is_empty() {
        return Ime::Preedit { text: String::new(), cursor: None };
    }
    let at = (cursor.max(0) as usize).min(text.chars().count());
    Ime::Preedit { text: text.to_string(), cursor: Some((at, at)) }
}

/// The name of GDK's cursor for a `CursorIcon` (CSS's names, which `gdk::Cursor::from_name` takes).
pub fn cursor_name(c: CursorIcon) -> &'static str {
    match c {
        CursorIcon::Default => "default",
        CursorIcon::PointingHand => "pointer",
        CursorIcon::Text => "text",
        CursorIcon::ResizeHorizontal => "ew-resize",
        CursorIcon::ResizeVertical => "ns-resize",
        CursorIcon::ResizeNwSe => "nwse-resize",
        CursorIcon::ResizeNeSw => "nesw-resize",
        CursorIcon::Grab => "grab",
        CursorIcon::Grabbing => "grabbing",
    }
}

/// The input method's cursor area (x, y, width, height in the widget's whole points) for a
/// caret's rect in points: never empty, so the candidate window has a place to go.
pub fn ime_area(r: fabric_ui::Rect) -> [i32; 4] {
    let (x, y) = (r.min.x.floor(), r.min.y.floor());
    [x as i32, y as i32, ((r.max.x.ceil() - x) as i32).max(1), ((r.max.y.ceil() - y) as i32).max(1)]
}

/// Where a window is on the screen, as a screen reader's bridge gives it (AccessKit's
/// `set_root_window_bounds`): its frame included (`outer`) and not (`inner`), each as x0, y0, x1,
/// y1 in pixels. From where GDK places the window's inside (`origin`), its frame's extents
/// (`frame`: x, y, width and height) and its inside's size, at `scale` pixels to the point. A frame
/// GDK hasn't measured yet is the inside. (On Wayland a window doesn't know where it is: its origin
/// is 0, 0 there.)
pub fn window_bounds(origin: (i32, i32), frame: (i32, i32, i32, i32), size: (i32, i32), scale: i32) -> ([f64; 4], [f64; 4]) {
    let k = f64::from(scale.max(1));
    let px = |x: i32| f64::from(x) * k;
    let inner = [px(origin.0), px(origin.1), px(origin.0 + size.0), px(origin.1 + size.1)];
    if frame.2 <= 0 || frame.3 <= 0 {
        return (inner, inner);
    }
    let f = [px(frame.0), px(frame.1), px(frame.0 + frame.2), px(frame.1 + frame.3)];
    let outer = [f[0].min(inner[0]), f[1].min(inner[1]), f[2].max(inner[2]), f[3].max(inner[3])];
    (outer, inner)
}

/// The file on this computer a dropped `text/uri-list` entry names, or None: an address that
/// isn't a `file:` one, a file on another host (`file://host/…`: only no host or `localhost` is
/// this computer), or one that can't be a path (a bad escape, one making `/` or NUL, a fragment,
/// no path). Escapes are decoded as bytes, so a name that isn't UTF-8 stays as it is on disk.
pub fn file_uri_path(uri: &str) -> Option<std::path::PathBuf> {
    let scheme = uri.get(..7)?;
    if !scheme.eq_ignore_ascii_case("file://") {
        return None;
    }
    let rest = &uri[7..];
    let slash = rest.find('/')?;
    let host = &rest[..slash];
    if !(host.is_empty() || host.eq_ignore_ascii_case("localhost")) || rest.contains('#') {
        return None;
    }
    let path = &rest.as_bytes()[slash..];
    let mut bytes = Vec::with_capacity(path.len());
    let mut i = 0;
    while i < path.len() {
        if path[i] == b'%' {
            let hex = |b: u8| char::from(b).to_digit(16);
            let b = hex(*path.get(i + 1)?)? * 16 + hex(*path.get(i + 2)?)?;
            if b == 0 || b == u32::from(b'/') {
                return None;
            }
            bytes.push(b as u8);
            i += 3;
        } else {
            bytes.push(path[i]);
            i += 1;
        }
    }
    #[cfg(unix)]
    let path = std::path::PathBuf::from(<std::ffi::OsString as std::os::unix::ffi::OsStringExt>::from_vec(bytes));
    #[cfg(not(unix))]
    let path = std::path::PathBuf::from(String::from_utf8(bytes).ok()?);
    Some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A drop from a file manager names local files by `file:` addresses: another host's file is
    /// never taken for this computer's at the same path (GLib's reading handed the host back
    /// apart, and it was dropped), and only addresses that are paths are kept.
    #[test]
    fn a_dropped_address_is_a_local_file_only_when_it_names_one() {
        use std::path::PathBuf;
        assert_eq!(file_uri_path("file:///home/a/My%20Notes.md"), Some(PathBuf::from("/home/a/My Notes.md")));
        assert_eq!(file_uri_path("FILE://localhost/tmp/x"), Some(PathBuf::from("/tmp/x")));
        assert_eq!(file_uri_path("file:///tmp/%E6%97%A5"), Some(PathBuf::from("/tmp/日")));
        // Another computer's, or not a file
        assert_eq!(file_uri_path("file://otherhost/etc/passwd"), None);
        assert_eq!(file_uri_path("file://localhost.example.com/etc/passwd"), None);
        for bad in ["https://example.com/a", "smb://server/share/a", "/tmp/x", "file:", "file://", "file:///a%2Fb", "file:///a%00b", "file:///a%zz", "file:///a%4", "file:///a#b", "file://é/x"] {
            assert_eq!(file_uri_path(bad), None, "{bad}");
        }
        // A name that isn't UTF-8 is kept as its bytes
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            assert_eq!(file_uri_path("file:///tmp/%FF").unwrap().as_os_str().as_bytes(), b"/tmp/\xff");
        }
    }

    #[test]
    fn keys_that_arent_characters() {
        assert_eq!(key_from_keyval(0xff51), Some(Key::Left));
        assert_eq!(key_from_keyval(0xff56), Some(Key::PageDown));
        assert_eq!(key_from_keyval(0xff0d), Some(Key::Enter));
        assert_eq!(key_from_keyval(0xff8d), Some(Key::Enter), "the keypad's Enter");
        assert_eq!(key_from_keyval(0xfe20), Some(Key::Tab), "Shift+Tab");
        assert_eq!(key_from_keyval(0xff67), Some(Key::ContextMenu));
        assert_eq!(key_from_keyval(0xffff), Some(Key::Delete));
        assert_eq!(key_from_keyval(0xff63), Some(Key::Insert));
        assert_eq!((key_from_keyval(0xffbe), key_from_keyval(0xffc2), key_from_keyval(0xffd5)), (Some(Key::F1), Some(Key::F5), Some(Key::F24)));
        assert_eq!(key_from_keyval(0xffd6), None, "F25");
    }

    #[test]
    fn keys_that_are_characters() {
        assert_eq!(key_from_keyval(b's' as u32), Some(Key::S));
        assert_eq!(key_from_keyval(b'S' as u32), Some(Key::S));
        assert_eq!(key_from_keyval(b' ' as u32), Some(Key::Space));
        assert_eq!(key_from_keyval(b'[' as u32), Some(Key::BracketLeft));
        assert_eq!(key_from_keyval(b'=' as u32), Some(Key::Equals));
        // The keypad's digits and signs
        assert_eq!((key_from_keyval(0xffb7), key_from_keyval(0xffab), key_from_keyval(0xffad)), (Some(Key::Num7), Some(Key::Plus), Some(Key::Minus)));
        // Cyrillic ы, and é: not keys of their own
        assert_eq!((key_from_keyval(0x6d9), key_from_keyval(0xe9)), (None, None));
    }

    #[test]
    fn keys_of_other_scripts_are_known_by_where_they_are() {
        // Evdev's S is 31, so its keycode is 39
        assert_eq!(key_from_keycode(39), Some(Key::S));
        assert_eq!(key_of(0x6d9, 39, true), Some(Key::S), "Ctrl+S on a Russian layout");
        assert_eq!(key_of(0x6d9, 39, false), None, "the letter typed, not a shortcut");
        // € (EuroSign, 0x20ac) typed with AltGr+E: no E key (E's keycode is 26)
        assert_eq!(key_of(0x20ac, 26, false), None);
        assert_eq!(key_of(b'q' as u32, 38, false), Some(Key::Q), "the meaning comes first (A's place on a French layout)");
        assert_eq!((key_from_keycode(10), key_from_keycode(19), key_from_keycode(61)), (Some(Key::Num1), Some(Key::Num0), Some(Key::Slash)));
        assert_eq!((key_from_keycode(22), key_from_keycode(9), key_from_keycode(0)), (None, None, None), "Backspace, Escape and nothing aren't characters");
        // Modifiers aren't keys, wherever they are
        assert_eq!(key_of(0xffe3, 37, true), None);
        assert_eq!(key_of(0xfe03, 108, true), None, "AltGr");
    }

    #[test]
    fn modifiers_and_ctrl_as_the_command_key() {
        let m = modifiers(mask::SHIFT | mask::CONTROL);
        assert!(m.shift && m.command && m.ctrl && !m.alt);
        assert!(m.matches(Modifiers::COMMAND_SHIFT));
        let alt = modifiers(mask::MOD1 | (1 << 1));
        assert!(alt.alt && !alt.shift && !alt.command, "Caps Lock isn't a modifier for shortcuts");
        assert!(modifiers(mask::CONTROL | mask::MOD1).command, "Ctrl+Alt is still a shortcut");
    }

    #[test]
    fn paste_is_ctrl_v_with_or_without_shift() {
        // V's keycode is 55
        assert!(is_paste(b'v' as u32, 55, mask::CONTROL));
        assert!(is_paste(0x6cd, 55, mask::CONTROL), "Ctrl+V on a Russian layout (м)");
        assert!(is_paste(b'V' as u32, 55, mask::CONTROL | mask::SHIFT), "Ctrl+Shift+V, which terminals paste with");
        assert!(!is_paste(b'v' as u32, 55, mask::CONTROL | mask::MOD1), "Ctrl+Alt+V");
        assert!(!is_paste(b'v' as u32, 55, 0), "V alone types v");
    }

    #[test]
    fn a_modifier_keys_own_event_changes_the_state() {
        assert_eq!(state_after_key(0xffe3, 0, true), mask::CONTROL);
        assert_eq!(state_after_key(0xffe4, mask::CONTROL | mask::SHIFT, false), mask::SHIFT);
        assert_eq!(state_after_key(0xffe9, 0, true), mask::MOD1);
        assert_eq!(state_after_key(b'a' as u32, mask::SHIFT, true), mask::SHIFT, "other keys leave it");
    }

    #[test]
    fn scrolling_up_and_left_move_the_content_down_and_right() {
        assert_eq!(scroll_delta(Scroll::Up), vec2(0.0, 40.0));
        assert_eq!(scroll_delta(Scroll::Down), vec2(0.0, -40.0));
        assert_eq!(scroll_delta(Scroll::Left), vec2(40.0, 0.0));
        assert_eq!(scroll_delta(Scroll::Smooth { dx: 0.5, dy: -0.25 }), vec2(-20.0, 10.0));
    }

    #[test]
    fn the_preedit_caret_stays_in_its_text() {
        assert_eq!(preedit("你好", 1), Ime::Preedit { text: "你好".into(), cursor: Some((1, 1)) });
        assert_eq!(preedit("你好", 9), Ime::Preedit { text: "你好".into(), cursor: Some((2, 2)) });
        assert_eq!(preedit("ni", -1), Ime::Preedit { text: "ni".into(), cursor: Some((0, 0)) });
        assert_eq!(preedit("", 0), Ime::Preedit { text: String::new(), cursor: None });
    }

    #[test]
    fn every_cursor_has_a_name() {
        assert_eq!(cursor_name(CursorIcon::PointingHand), "pointer");
        assert_eq!(cursor_name(CursorIcon::Text), "text");
        assert_eq!(cursor_name(CursorIcon::ResizeNeSw), "nesw-resize");
    }

    #[test]
    fn the_input_methods_area_covers_the_caret_and_is_never_empty() {
        let caret = fabric_ui::Rect::from_min_size(vec2(10.5, 20.2), vec2(0.0, 16.0));
        assert_eq!(ime_area(caret), [10, 20, 1, 17]);
    }

    /// The keyvals above are GDK's own: X11's keysyms, as `gdk/gdkkeysyms.h` and X11's
    /// `keysymdef.h` number them (a table kept here; Fabric UI's end-to-end tests check the same
    /// against GDK's constants in `gtk_keyvals`).
    #[test]
    fn keyvals_match_gdks() {
        let keysyms = [
            ("BackSpace", 0xff08, keyval::BACKSPACE), ("Tab", 0xff09, keyval::TAB), ("Return", 0xff0d, keyval::RETURN), ("Escape", 0xff1b, keyval::ESCAPE),
            ("Home", 0xff50, keyval::HOME), ("Left", 0xff51, keyval::LEFT), ("Page_Down", 0xff56, keyval::PAGE_DOWN), ("End", 0xff57, keyval::END),
            ("Insert", 0xff63, keyval::INSERT), ("Menu", 0xff67, keyval::MENU), ("ISO_Left_Tab", 0xfe20, keyval::ISO_LEFT_TAB), ("Delete", 0xffff, keyval::DELETE),
            ("KP_Enter", 0xff8d, keyval::KP_ENTER), ("KP_Left", 0xff96, keyval::KP_LEFT), ("KP_Delete", 0xff9f, keyval::KP_DELETE), ("KP_Add", 0xffab, keyval::KP_ADD),
            ("KP_0", 0xffb0, keyval::KP_0), ("KP_9", 0xffb9, keyval::KP_9), ("KP_Equal", 0xffbd, keyval::KP_EQUAL), ("F1", 0xffbe, keyval::F1), ("F24", 0xffd5, keyval::F24),
            ("Shift_L", 0xffe1, keyval::SHIFT_L), ("Control_R", 0xffe4, keyval::CONTROL_R), ("Alt_L", 0xffe9, keyval::ALT_L), ("Meta_R", 0xffe8, keyval::META_R),
        ];
        for (name, keysym, ours) in keysyms {
            assert_eq!(ours, keysym, "{name}");
        }
        // GdkModifierType's
        assert_eq!(mask::SHIFT, 1 << 0);
        assert_eq!(mask::CONTROL, 1 << 2);
        assert_eq!(mask::MOD1, 1 << 3);
    }

    #[test]
    fn a_windows_bounds_are_its_inside_and_its_frame_in_pixels() {
        let (outer, inner) = window_bounds((100, 50), (90, 20, 420, 340), (400, 300), 2);
        assert_eq!(inner, [200.0, 100.0, 1000.0, 700.0]);
        assert_eq!(outer, [180.0, 40.0, 1020.0, 720.0]);
        // A frame not measured yet: the inside
        let (outer, inner) = window_bounds((0, 0), (0, 0, 0, 0), (400, 300), 1);
        assert_eq!(outer, inner);
    }
}
