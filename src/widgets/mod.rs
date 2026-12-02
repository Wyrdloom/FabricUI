//! The widget set, as methods on [`Ui`](crate::Ui):
//!
//! - text: `label`, `heading`, `small`, `weak`, `colored_label`, `wrapped_label`
//! - buttons: `button`, `button_with`, `small_button`, `checkbox`, `toggle`, `radio`,
//!   `radio_value`, `selectable`, `segmented`
//! - values: `slider`, `drag_value`, `text_edit`, `combo`, `color_edit`
//! - structure: `separator`, `group`, `panel`, `collapsing`, `tree_node`, `scroll_area`,
//!   `tabs`, `tooltip`, `image`

mod basic;
mod color;
mod containers;
mod popup;
mod text_edit;
mod value;

pub use containers::CollapsingResponse;
