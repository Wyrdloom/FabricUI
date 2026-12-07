#![cfg(target_os = "linux")]
//! fabric_gtk's keyvals and modifier masks are GDK's own: checked against GDK's constants here,
//! and against a table of X11's keysyms in fabric_gtk's unit tests (`convert`), which need no GTK.

use fabric_gtk::convert::{keyval, mask};
use fabric_gtk::gtk::gdk;

#[test]
fn keyvals_match_gdks() {
    use gdk::keys::constants as k;
    let pairs = [
        (k::BackSpace, keyval::BACKSPACE), (k::Tab, keyval::TAB), (k::Return, keyval::RETURN), (k::Escape, keyval::ESCAPE),
        (k::Home, keyval::HOME), (k::Left, keyval::LEFT), (k::Page_Down, keyval::PAGE_DOWN), (k::End, keyval::END),
        (k::Insert, keyval::INSERT), (k::Menu, keyval::MENU), (k::ISO_Left_Tab, keyval::ISO_LEFT_TAB), (k::Delete, keyval::DELETE),
        (k::KP_Enter, keyval::KP_ENTER), (k::KP_Left, keyval::KP_LEFT), (k::KP_Delete, keyval::KP_DELETE), (k::KP_Add, keyval::KP_ADD),
        (k::KP_0, keyval::KP_0), (k::KP_9, keyval::KP_9), (k::KP_Equal, keyval::KP_EQUAL), (k::F1, keyval::F1), (k::F24, keyval::F24),
        (k::Shift_L, keyval::SHIFT_L), (k::Control_R, keyval::CONTROL_R), (k::Alt_L, keyval::ALT_L), (k::Meta_R, keyval::META_R),
    ];
    for (gdk, ours) in pairs {
        assert_eq!(*gdk, ours, "{}", gdk.name().unwrap_or_default());
    }
    assert_eq!(gdk::ModifierType::CONTROL_MASK.bits(), mask::CONTROL);
    assert_eq!(gdk::ModifierType::MOD1_MASK.bits(), mask::MOD1);
    assert_eq!(gdk::ModifierType::SHIFT_MASK.bits(), mask::SHIFT);
}
