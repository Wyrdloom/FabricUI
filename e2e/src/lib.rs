//! Fabric UI's end-to-end tests, in `tests/`: what the unit tests check against stand-ins (the
//! software renderer for the GPU, in-memory fonts for the system's, Rust fakes for GTK's events
//! and for programs run), checked again against the real thing: wgpu on this computer's GPU,
//! GTK windows on its display, the system's fonts, PowerShell and git, and AT-SPI (the demo read
//! as a screen reader reads it, by `tests/atspi.rs`, from the crate's `atspi-app`).
//!
//! They need that environment and fail without it, never skip. Publish.ps1 runs them on a
//! developer's computer (`cargo test -p fabric_ui_e2e`); `cargo test` elsewhere and CI leave this
//! crate out, so the unit tests there need nothing outside the repository.
