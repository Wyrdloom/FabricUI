//! # FabricUI
//!
//! An immediate-mode GUI widget library for desktop tools, rendered with wgpu. It has no
//! dependency on the rest of Fabric, so other projects can use it as is.
//!
//! Each frame the app describes its UI and reads what happened from the widgets' return
//! values:
//!
//! ```ignore
//! let output = ctx.run(input, panel_rect, |ui| {
//!     ui.heading("Lights");
//!     if ui.button("Add light").clicked() {
//!         lights.push(Light::default());
//!     }
//!     ui.slider(&mut strength, 0.0..=10.0, "Strength");
//! });
//! renderer.prepare(&device, &queue, &mut ctx.fonts, &output, screen_size_px, ctx.pixels_per_point());
//! renderer.paint(&mut render_pass, target_size_px);
//! ```
//!
//! - [`Context`] holds the theme, fonts and the state widgets keep between frames (focus,
//!   scroll offsets, open sections).
//! - [`Ui`] places widgets (vertical, horizontal, wrapped, columns) and hit-tests them.
//! - [`UiRenderer`] draws a frame's [`FrameOutput`] in one render pass; [`OffscreenRenderer`]
//!   draws it into an image in memory, without a window; [`SoftwareRenderer`] does the same on
//!   the CPU, with no GPU (for tests), and [`FrameRenderer`] is either.
//! - Text uses real fonts from a glyph atlas; Noto Sans is bundled as the default. Text is
//!   shaped, and characters Noto Sans lacks come from other fonts (see [`Fonts`], and the
//!   features for right-to-left text, Arabic, colour emoji and the system's fonts).
//! - [`svg::rasterize`] draws an SVG picture in its own colours; `widgets::Icon` draws one in a
//!   single colour.

pub mod access;
#[cfg(feature = "accesskit")]
pub mod access_bridge;
mod context;
mod geom;
pub mod harness;
pub mod images;
mod input;
pub mod keymap;
mod look;
pub mod offscreen;
mod paint;
mod path;
mod render;
pub mod remote;
pub mod software;
pub mod svg;
#[cfg(test)]
mod testing;
mod text;
mod theme;
#[cfg(feature = "themes")]
pub mod themes;
mod ui;
pub mod widgets;
#[cfg(feature = "winit")]
pub mod winit_drag;
#[cfg(feature = "winit")]
pub mod winit_input;

pub use access::{AccessAction, AccessNode, AccessRequest, AccessTree, Role, SortDirection, Toggled};
pub use context::{Context, CursorIcon, FrameOutput, Id, ImageData, ImageFreer, ImeOutput, LoadedImages, TabOut, LOADED_IMAGE_IDS};
pub use harness::Harness;
pub use geom::{Color, Rect, Vec2, hsv_to_rgb, rgb_to_hsv, vec2};
pub use input::{AltTap, ButtonState, Ime, ImeChange, ImeFocus, ImeGuard, InputEvent, InputQueue, Key, MAX_ACCESS_REQUESTS, MAX_HELD_FRAMES, MAX_HELD_KEYS, Modifiers, PasteId, UiInput, is_paste_shortcut};
pub use keymap::{Action, Binding, KeyChord, Keymap, Press};
pub use offscreen::{FrameRenderer, ImageFormat, OffscreenError, OffscreenRenderer};
pub use software::SoftwareRenderer;
pub use paint::{DrawCmd, LayerId, Painter, PopupOutput, Quad, SpanColors, TextureId};
pub use path::PathError;
pub use render::UiRenderer;
pub use text::{Atlas, AtlasHeld, AtlasUpdate, DEFAULT_FONT, Decoration, DecorationKind, FontId, Fonts, Galley, PlacedGlyph, Row, SharedGalley, SpanStyle};
pub use look::{Glows, HeadingStyle, Mark, SegmentLook, Texture};
pub use theme::{Accessibility, ButtonStyle, Look, Palette, Theme, Variant, WidgetVisuals, contrast, hex, luminance, readable};
pub use ui::{Direction, Response, Sense, Ui};
pub use widgets::{IconColors, IconFlip, IconShape, IconSpec, IconStyle, Pagination, RichResponse, RichSpan, RichText, Shade, ShadeMix, TilePart, TileSelect};
