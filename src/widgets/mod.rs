//! The widget set, as methods on [`Ui`](crate::Ui):
//!
//! - text: `label`, `heading`, `small`, `weak`, `colored_label`, `wrapped_label`
//! - rich text: `rich_label` (spans of their own weight, slant, size and colour, inline code,
//!   links, headings), `selectable_label` (text to select and copy with the keyboard too),
//!   `markdown` (markdown read into rich text, or into blocks with `markdown_blocks`),
//!   `markdown_view` (those blocks drawn as GitHub's rendered markdown reads, `MarkdownStyle`)
//! - selecting text: every label, heading and rich text is selected with the mouse and copied
//!   as a browser's page text is, across the text widgets of a region (`text_region`,
//!   `unselectable_text`; see `text_select`)
//! - buttons: `button`, `button_with`, `small_button`, `checkbox`, `toggle`, `radio`,
//!   `radio_value`, `selectable`, `segmented`, `segmented_pictures` (Web UI's switch of icon options)
//! - pages: `pagination` (Web UI's `webui-pagination`, with `Pagination`)
//! - values: `slider`, `drag_value`, `text_edit`, `combo`, `tile_select` (options as a grid of tiles with
//!   pictures, Web UI's `webui-select`), `color_edit`
//! - structure: `separator`, `group`, `panel`, `collapsing`, `tree_node`, `scroll_area`,
//!   `tabs`, `tooltip`, `image`
//! - lists: `virtual_list` (tens of thousands of rows, only those in view drawn), `table`
//!   (columns that sort, resize and move), `tree` (with `tree_node`s, moved among with the keys,
//!   names typed quickly going to their item),
//!   `split` (panes with a splitter between), `tab_bar` (tabs that wrap, move and close)
//! - text tools: `terminal` (a terminal's grid of cells), `code_editor` (see [`code_editor`])
//! - menus: `context_menu`, `menu_bar`, `menu`, `submenu`, `menu_item`, `menu_item_shortcut`,
//!   `menu_check`, `menu_separator`
//! - dialogs: `dialog`, `Dialog`, `confirm_dialog`
//! - animation: `animate_bool` (a value easing between two states on the frames' clock),
//!   `with_opacity` (what a closure draws, faded); popups, dialogs, tooltips and floating areas
//!   come and go as a desktop's windows do (`motion`: `Motion`, `area_motion`, `transformed`)
//! - messages: `Toasts` (`show_toasts`), `action_row`, `action_note`, `clear_action_note`
//! - drag and drop: `drag_source`, `drop_target` (from the keyboard too: Ctrl+Shift+Space on the
//!   focused widget picks it up, Tab or the arrows move it, Enter drops it)
//! - `badge`, `icon`, `icon_button` (`Icon`, from SVG path data or Web UI's icons)

pub mod animate;
mod badge;
mod chart;
mod tile_select;
mod basic;
pub mod code_editor;
mod color;
mod containers;
mod list;
mod dialog;
pub(crate) mod dnd;
mod icon;
mod icon_style;
mod near_view;
mod menu;
pub mod motion;
mod note;
mod number_field;
mod pagination;
mod picture_switch;
mod popup;
mod found;
mod markdown;
mod markdown_view;
mod rich_text;
mod split;
mod tab_bar;
mod table;
mod terminal;
mod text_edit;
mod text_select;
pub(crate) use text_select::{TextSelect, begin_frame as text_select_begin_frame, end_frame as text_select_end_frame};
// (Where words start, for screen readers' text runs as for moving by words)
#[cfg(feature = "accesskit")]
pub(crate) use text_edit::is_word;
#[cfg(all(test, feature = "accesskit"))]
pub(crate) use text_edit::prev_word;
mod transition;
mod tree;
mod toast;
mod value;

/// The kinds of widget state kept until the app ends, though their widgets aren't drawn (the
/// rest is dropped once its widget hasn't been drawn for a while: see `Memory::forget_unseen`).
/// Kept: what the user set and expects to find again (a section opened or shut, a split's or
/// column's size, how far a scroll area, list, table or tree was scrolled and where its
/// keyboard was), and the shared state of toasts, notes, the icon cache and drag and drop.
/// Dropped: what a widget only needs while it's on screen (a text field's caret and undo, a
/// selection in a label, an open menu's, dialog's or value field's state, a tab being dragged,
/// a request to scroll something into view, which is for the frame it's made in).
pub(crate) fn kept_state(t: std::any::TypeId) -> bool {
    use std::any::TypeId;
    [
        TypeId::of::<containers::OpenState>(),
        TypeId::of::<containers::ScrollState>(),
        TypeId::of::<split::SizeState>(),
        TypeId::of::<split::ShownPane>(),
        TypeId::of::<list::ListMemory>(),
        TypeId::of::<tree::TreeMemory>(),
        TypeId::of::<table::SideScroll>(),
        TypeId::of::<table::ColumnOrder>(),
        TypeId::of::<toast::Toasts>(),
        TypeId::of::<note::Notes>(),
        TypeId::of::<icon::IconCache>(),
        TypeId::of::<dnd::DragState>(),
        TypeId::of::<pagination::SharedPerPage>(),
    ]
    .contains(&t)
}

/// Whether kept state `v` holds only what its widget starts with (a section never opened or
/// shut, a scroll area at its top, a split never moved): no more use than none, so it's dropped
/// with the rest once its widget isn't drawn for a while.
pub(crate) fn at_rest(v: &dyn std::any::Any) -> bool {
    if let Some(s) = v.downcast_ref::<containers::OpenState>() {
        return s.at_rest();
    }
    if let Some(s) = v.downcast_ref::<containers::ScrollState>() {
        return s.at_rest();
    }
    if let Some(s) = v.downcast_ref::<split::SizeState>() {
        return s.at_rest();
    }
    if let Some(s) = v.downcast_ref::<split::ShownPane>() {
        return s.at_rest();
    }
    if let Some(s) = v.downcast_ref::<list::ListMemory>() {
        return s.at_rest();
    }
    if let Some(s) = v.downcast_ref::<tree::TreeMemory>() {
        return s.at_rest();
    }
    if let Some(s) = v.downcast_ref::<table::SideScroll>() {
        return s.at_rest();
    }
    if let Some(s) = v.downcast_ref::<table::ColumnOrder>() {
        return s.at_rest();
    }
    false
}

/// Trims kept state `v` whose widget hasn't been drawn for a while to what the user set (a
/// list's measured heights and a tree's items go, where they were scrolled to stays).
pub(crate) fn trim_unseen(v: &mut dyn std::any::Any) {
    if let Some(s) = v.downcast_mut::<list::ListMemory>() {
        s.trim();
    }
    if let Some(s) = v.downcast_mut::<tree::TreeMemory>() {
        s.trim();
    }
}

/// Drops what kept state `v` holds for parts not drawn for `after` frames by frame `now` (the
/// notes of rows no longer drawn).
pub(crate) fn forget_within(v: &mut dyn std::any::Any, now: u64, after: u64) {
    if let Some(n) = v.downcast_mut::<note::Notes>() {
        n.forget(now, after);
    }
}

pub(crate) use menu::end_frame as menu_end_frame;
pub(crate) use motion::end_frame as motion_end_frame;

pub use code_editor::{CODE_CLASSES, CodeEditor, CodeEditorResponse, EditorView, CodeTheme, Completion, CompletionRequest, Diagnostic, EditorEvent, FoldRange, LineTone, Severity, ToneArea, Signature, TokenUnits, code_class};
pub use containers::CollapsingResponse;
pub use popup::ChoicePopup;
pub use tile_select::{TilePart, TileSelect};
pub use list::{ListOptions, ListResponse, ListRow, Selection};
pub use split::{CollapsingSplitResponse, SplitDirection, SplitOptions, SplitPane, SplitResponse};
pub use tab_bar::{TabBarOptions, TabBarResponse};
pub use table::{Column, RowDetail, TableCell, TableResponse, TableSort};
pub use tree::TreeResponse;
pub use markdown::{AlertKind, ColumnAlign, LineBreaks, ListItem, MarkdownBlock, MarkdownLinks, MarkdownOptions, fence_info, markdown, markdown_blocks, markdown_with, markdown_with_options, task_states, toggle_task, toggle_task_read};
pub use markdown_view::{MarkdownHooks, MarkdownResponse, MarkdownStyle};
pub use found::Found;
pub use rich_text::{RichResponse, RichSpan, RichText};
pub use terminal::{Cell, CellFlags, CursorShape, GridPoint, TermColor, TerminalCursor, TerminalGrid, TerminalInput, TerminalResponse, TerminalTheme, TerminalViewState, is_wide};
pub use dialog::Dialog;
pub(crate) use dialog::SETTLE;
pub use motion::Motion;
pub use icon::{Icon, IconError, Shade};
pub(crate) use icon::{svg_color, tag_end};
pub use icon_style::{IconColors, IconFlip, IconLayer, IconShape, IconSpec, IconStyle, ShadeMix, mix};
pub use toast::{Toast, Toasts};
pub use pagination::{PER_PAGE_SIZES, Pagination};
pub use chart::{ChartBar, chart_number};
