//! Fabric UI's end-to-end tests, in `tests/`: what the unit tests check against stand-ins (the
//! software renderer for the GPU, in-memory fonts for the system's, Rust fakes for GTK's events
//! and for programs run), checked again against the real thing: wgpu on this computer's GPU,
//! GTK windows on its display, the system's fonts, PowerShell and git, and AT-SPI (the demo read
//! as a screen reader reads it, by `tests/atspi.rs`, from the crate's `atspi-app`).
//!
//! They need that environment and fail without it, never skip. Publish.ps1 runs them on a
//! developer's computer (`cargo test -p fabric_ui_e2e`); `cargo test` elsewhere and CI leave this
//! crate out, so the unit tests there need nothing outside the repository.

/// Starts GTK for a check in real GTK windows, with GTK's own input method
/// (`gtk-im-context-simple`) for the area's text fields, whatever this computer's is: one that
/// answers on a later turn of the main loop (IBus, Fcitx, chosen by `GTK_IM_MODULE` or GTK's
/// settings) would type a key the check sends after the check has looked for it.
///
/// Call it first in a check that has its test binary to itself, before anything starts a thread:
/// it sets the process's environment.
#[cfg(target_os = "linux")]
pub fn start_gtk() {
    // SAFETY: the check's own process, one test in it, and nothing started yet that reads the
    // environment on another thread
    unsafe { std::env::set_var("GTK_IM_MODULE", "gtk-im-context-simple") };
    fabric_gtk::gtk::init().expect("GTK starts (a display)");
}
