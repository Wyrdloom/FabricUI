//! Pages of a list, as Web UI's `webui-pagination` shows them: First and Previous, the page numbers around the
//! current one with the current page as a field to type a page into, Next and Last, then the page size ("Per page",
//! shared by every pagination, as Web UI's `session-pagination-per-page` is) and the total count.

use crate::access::Role;
use crate::context::Id;
use crate::geom::vec2;
use crate::input::{InputEvent, Key};
use crate::ui::{Direction, Response, Ui};

/// The page sizes offered when none are given (Web UI's `defaultPerPageSizes`).
pub const PER_PAGE_SIZES: [usize; 4] = [10, 20, 50, 100];

thread_local! {
    /// Web UI's caret and caret-line icons (cdn/icons), which its pagination's buttons show.
    static CARETS: [Option<super::Icon>; 2] = [
        super::Icon::from_webui(include_str!("webui_icons/caret.webui")).ok().map(|i| i.filled(true)),
        super::Icon::from_webui(include_str!("webui_icons/caret-line.webui")).ok().map(|i| i.filled(true)),
    ];
}

/// A pagination's settings and where it is, kept by the app: `Ui::pagination` changes `page` and `per_page`.
#[derive(Clone, Debug, PartialEq)]
pub struct Pagination {
    /// The page shown, from 1.
    pub page: usize,
    pub per_page: usize,
    /// How many items there are.
    pub total: usize,
    /// How many page numbers show, the current one's field among them (Web UI's `max-pages`; 0 shows none).
    pub max_pages: usize,
    /// Previous on the first page goes to the last, and Next on the last to the first (Web UI's `loop`).
    pub looped: bool,
    /// The page sizes offered (`per-page-options`); empty offers `PER_PAGE_SIZES`. `per_page` is always offered.
    pub per_page_options: Vec<usize>,
    /// No page size choice (`hide-per-page`).
    pub hide_per_page: bool,
    /// Only the page numbers and the field (`hide-prev-next-buttons`).
    pub hide_prev_next: bool,
    /// No page numbers beside the field (`hide-pages`).
    pub hide_pages: bool,
}

impl Default for Pagination {
    fn default() -> Self {
        Pagination { page: 1, per_page: 20, total: 0, max_pages: 10, looped: false, per_page_options: Vec::new(), hide_per_page: false, hide_prev_next: false, hide_pages: false }
    }
}

/// The page size last chosen in any pagination, which every other one takes up when it offers it.
#[derive(Default)]
pub(crate) struct SharedPerPage(pub(crate) Option<usize>);

/// Where the shared page size is kept.
pub(crate) fn shared_id() -> Id {
    Id::new("fabric-ui-pagination-per-page")
}

/// The page field's text while it's typed in.
#[derive(Default)]
struct PageField(String);

impl Pagination {
    /// A pagination of `total` items, `per_page` a page.
    pub fn new(total: usize, per_page: usize) -> Pagination {
        Pagination { total, per_page, ..Pagination::default() }
    }

    /// How many pages there are (none for no items).
    pub fn page_count(&self) -> usize {
        self.total.div_ceil(self.per_page.max(1))
    }

    /// The items on the page shown, by index.
    pub fn range(&self) -> std::ops::Range<usize> {
        let per = self.per_page.max(1);
        let start = (self.page.max(1) - 1).saturating_mul(per).min(self.total);
        start..start.saturating_add(per).min(self.total)
    }

    /// Goes to `page`, kept within the pages there are; whether that changed it.
    pub fn go(&mut self, page: usize) -> bool {
        let page = page.clamp(1, self.page_count().max(1));
        let changed = page != self.page;
        self.page = page;
        changed
    }

    /// The page sizes offered, smallest first: none with `hide_per_page` or a page of one item.
    pub fn sizes(&self) -> Vec<usize> {
        if self.hide_per_page || self.per_page == 1 {
            return Vec::new();
        }
        let mut sizes: Vec<usize> = if self.per_page_options.is_empty() { PER_PAGE_SIZES.to_vec() } else { self.per_page_options.iter().copied().filter(|n| *n > 0).collect() };
        if !sizes.contains(&self.per_page) {
            sizes.push(self.per_page);
        }
        sizes.sort_unstable();
        sizes.dedup();
        sizes
    }

    /// The page numbers shown, the current one included (as its field), as Web UI picks them: `max_pages` of them
    /// with the current one in the middle where it can be.
    pub fn numbers(&self) -> Vec<usize> {
        let count = self.page_count();
        if self.hide_pages || self.max_pages == 0 || count == 0 {
            return vec![self.page];
        }
        let mp = self.max_pages;
        let mut start = self.page.saturating_sub(mp / 2).max(1);
        let mut end = start.saturating_add(mp - 1);
        if end > count {
            end = count;
            if start > 1 {
                start = end.saturating_sub(mp - 1).max(1);
            }
        }
        (start..=end).collect()
    }
}

/// `n` with commas between thousands, as `toLocaleString('en-US')` writes it.
fn grouped(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

impl Ui<'_> {
    /// `p`'s pages, as Web UI's `webui-pagination` shows them, at the right of the row: First and Previous (Web UI's
    /// caret buttons), the page numbers around the current page with the current one as a field to type a page into
    /// (Up and Down step it), Next and Last, and under them "Per page" with the sizes offered and "Total:" with the
    /// count. First and Last show from five pages, and are off on the first and last page; Previous and Next from two;
    /// nothing shows for no items. Choosing a page size chooses it for every pagination that offers it. `changed()`
    /// when the page or page size changed.
    pub fn pagination(&mut self, p: &mut Pagination) -> Response {
        let id = self.next_id();
        let start = self.cursor();
        let mut out = Response { id, rect: crate::geom::Rect::from_min_size(start, vec2(0.0, 0.0)), enabled: self.enabled, ..Response::default() };
        // (Another pagination's page size, chosen since, when this one offers it)
        let sizes = p.sizes();
        if let Some(shared) = self.ctx.state::<SharedPerPage>(shared_id()).0
            && shared != p.per_page
            && sizes.contains(&shared)
        {
            p.per_page = shared;
            out.changed = true;
        }
        let count = p.page_count();
        if count == 0 {
            p.page = 1;
            return out;
        }
        if p.page == 0 || p.page > count {
            p.page = p.page.clamp(1, count);
            out.changed = true;
        }
        let theme = self.theme().clone();
        let h = theme.row_height;
        let gap = theme.item_spacing.x;
        let numbers = p.numbers();
        let pages_shown = count > 1;
        let (prev_next, first_last) = (!p.hide_prev_next && count >= 2, !p.hide_prev_next && count >= 5);
        let digit_w = self.layout_text("0", theme.text_size, None).size.x;
        let field_w = (p.page.to_string().len() as f32 + 5.0) * digit_w + theme.button_padding.x;
        let number_w = |ui: &mut Ui, n: usize| ui.layout_text(&n.to_string(), theme.text_size, None).size.x + theme.button_padding.x * 2.0;
        // The row's width, to place it at the right
        let mut widths: Vec<f32> = Vec::new();
        if first_last {
            widths.push(h);
        }
        if prev_next {
            widths.push(h);
        }
        if pages_shown {
            for n in &numbers {
                widths.push(if *n == p.page { field_w } else { number_w(self, *n) });
            }
        }
        if prev_next {
            widths.push(h);
        }
        if first_last {
            widths.push(h);
        }
        let row_w: f32 = widths.iter().sum::<f32>() + gap * widths.len().saturating_sub(1) as f32;
        let group = self.make_id(("pagination", id));
        let mut target: Option<usize> = None;
        let field_id = group.with("page");
        if !widths.is_empty() {
            self.access_node(group, out.rect, Role::Toolbar, "Pages");
            self.with_access_parent(group, |ui| {
                ui.horizontal_wrapped(|ui| {
                    let room = ui.available_width();
                    // (A little to spare, so rounding never wraps the last button)
                    if row_w + 2.0 < room {
                        ui.add_space(room - row_w - 2.0);
                    }
                    let caret = |ui: &mut Ui, line: bool, degrees: f32, label: &str, enabled: bool| {
                        let icon = CARETS.with(|c| c[usize::from(line)].clone()).map(|i| i.transformed(1.0, degrees, false, false));
                        ui.add_enabled(enabled, |ui| match icon {
                            Some(icon) => {
                                let r = ui.icon_button(&icon, label);
                                ui.tooltip(&r, label);
                                r
                            }
                            None => ui.button(label),
                        })
                    };
                    if first_last && caret(ui, true, 270.0, "First page", p.page > 1).clicked {
                        target = Some(1);
                    }
                    if prev_next && caret(ui, false, 270.0, "Previous page", true).clicked {
                        target = Some(if p.page > 1 { p.page - 1 } else if p.looped { count } else { 1 });
                    }
                    if pages_shown {
                        for n in &numbers {
                            if *n == p.page {
                                let rect = ui.allocate(vec2(field_w, h));
                                // Up and Down step the page, as a number field's spinner does
                                if ui.ctx.has_focus(field_id) {
                                    while let Some(InputEvent::Key(k)) = ui.take_event(|e| matches!(e, InputEvent::Key(Key::Up | Key::Down))) {
                                        let at = target.unwrap_or(p.page);
                                        target = Some(if k == Key::Up { (at + 1).min(count) } else { at.saturating_sub(1).max(1) });
                                    }
                                }
                                let mut text = std::mem::take(&mut ui.ctx.state::<PageField>(field_id.with("text")).0);
                                if !ui.ctx.has_focus(field_id) || target.is_some() {
                                    text = p.page.to_string();
                                }
                                let r = ui.text_field_at(rect, field_id, &mut text, "Page number", false);
                                if r.changed
                                    && let Ok(n) = text.trim().parse::<usize>()
                                    && n >= 1
                                {
                                    target = Some(n.min(count));
                                }
                                if let Some(node) = ui.access_get(field_id) {
                                    node.role = Role::SpinButton;
                                    node.numeric = Some(crate::access::Numeric { value: p.page as f64, min: Some(1.0), max: Some(count as f64), step: Some(1.0) });
                                }
                                ui.ctx.state::<PageField>(field_id.with("text")).0 = text;
                            } else {
                                let r = ui.button(&n.to_string());
                                ui.access(&r, Role::Button, &format!("Page {n}"));
                                if r.clicked {
                                    target = Some(*n);
                                }
                            }
                        }
                    }
                    if prev_next && caret(ui, false, 90.0, "Next page", true).clicked {
                        target = Some(if p.page < count { p.page + 1 } else if p.looped { 1 } else { count });
                    }
                    if first_last && caret(ui, true, 90.0, "Last page", p.page < count).clicked {
                        target = Some(count);
                    }
                })
            });
            let used = crate::geom::Rect::from_min_max(start, vec2(self.max_rect().max.x, self.cursor().y));
            self.set_access_rect(group, used);
        }
        // Per page and the total, at the right of the row under them
        let total_text = grouped(p.total);
        // (Half a character between "Total:" and the count, as Web UI pads it)
        let space = (digit_w * 0.5).round();
        let label_w = self.layout_text("Total:", theme.text_size, None).size.x + space + self.layout_text(&total_text, theme.text_size, None).size.x + 1.0;
        let mut chosen = sizes.iter().position(|n| *n == p.per_page).unwrap_or(0);
        let names: Vec<String> = sizes.iter().map(|n| n.to_string()).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let per_w = if sizes.is_empty() { 0.0 } else { self.layout_text("Per page", theme.text_size, None).size.x + gap + names.iter().map(|n| self.layout_text(n, theme.text_size, None).size.x).fold(0.0, f32::max) + theme.button_padding.x * 2.0 + theme.text_size + 8.0 + digit_w * 2.0 };
        let mut picked: Option<usize> = None;
        self.horizontal_wrapped(|ui| {
            let room = ui.available_width();
            let want = label_w + if sizes.is_empty() { 0.0 } else { per_w + gap };
            if want + 2.0 < room {
                ui.add_space(room - want - 2.0);
            }
            if !sizes.is_empty() {
                let row = ui.allocate(vec2(per_w - digit_w * 2.0, h));
                let mut child = ui.child_ui(row, Direction::Horizontal { wrap: false });
                let r = child.combo("Per page", &mut chosen, &names);
                if let Some(node) = child.access_get(r.id) {
                    node.label = "Items per page".into();
                }
                if r.changed {
                    picked = sizes.get(chosen).copied();
                }
                drop(child);
                ui.add_space(digit_w * 2.0);
            }
            let total = ui.allocate(vec2(label_w, h));
            let g = ui.layout_text("Total:", theme.text_size, None);
            let y = total.center().y - g.size.y / 2.0;
            ui.paint_galley(vec2(total.min.x, y), &g, theme.text);
            let n = ui.layout_text(&total_text, theme.text_size, None);
            // (Strong, drawn twice a little apart, as the default font has no bold face)
            ui.paint_galley(vec2(total.min.x + g.size.x + space, y), &n, theme.strong_text);
            ui.paint_galley(vec2(total.min.x + g.size.x + space + 0.6, y), &n, theme.strong_text);
            let tid = ui.next_id();
            ui.access_node(tid, total, Role::Label, &format!("Total: {total_text}"));
        });
        if let Some(size) = picked
            && size != p.per_page
        {
            p.per_page = size;
            self.ctx.state::<SharedPerPage>(shared_id()).0 = Some(size);
            // (A larger page can leave the page past the end)
            p.page = p.page.clamp(1, p.page_count().max(1));
            out.changed = true;
        }
        if let Some(page) = target
            && p.go(page)
        {
            out.changed = true;
        }
        out.rect = crate::geom::Rect::from_min_max(start, vec2(self.max_rect().max.x, self.cursor().y));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Harness;

    fn harness(p: Pagination) -> Harness<'static, Pagination> {
        let mut h = Harness::new_state(|ui, p: &mut Pagination| {
            ui.pagination(p);
        }, p);
        h.set_size(vec2(700.0, 300.0));
        h.step();
        h
    }

    #[test]
    fn a_pagination_counts_pages_and_shows_the_numbers_around_the_current_one() {
        let mut p = Pagination::new(372, 20);
        p.max_pages = 3;
        assert_eq!(p.page_count(), 19);
        assert_eq!(p.numbers(), vec![1, 2, 3]);
        p.page = 10;
        assert_eq!(p.numbers(), vec![9, 10, 11]);
        p.page = 19;
        assert_eq!(p.numbers(), vec![17, 18, 19]);
        assert_eq!(p.range(), 360..372);
        assert_eq!(p.sizes(), vec![10, 20, 50, 100]);
        p.per_page = 25;
        assert_eq!(p.sizes(), vec![10, 20, 25, 50, 100]);
        p.hide_per_page = true;
        assert!(p.sizes().is_empty());
        assert_eq!(grouped(1234567), "1,234,567");
        assert_eq!(grouped(372), "372");
    }

    /// A page size or a count of numbers as large as a number can be is kept to the items and pages there are
    /// (adding them overflowed).
    #[test]
    fn the_largest_page_size_and_count_of_numbers_keep_to_what_there_is() {
        let mut p = Pagination::new(10, usize::MAX);
        p.page = 2;
        assert_eq!(p.range(), 10..10);
        let mut p = Pagination::new(372, 20);
        p.max_pages = usize::MAX;
        p.page = 3;
        assert_eq!(p.numbers(), (1..=19).collect::<Vec<_>>());
    }

    #[test]
    fn its_buttons_go_to_the_first_previous_numbered_next_and_last_pages() {
        let mut p = Pagination::new(372, 20);
        p.max_pages = 3;
        p.looped = true;
        let mut h = harness(p);
        assert!(h.get(Role::Button, "First page").disabled);
        assert!(h.query(Role::Label, "Total: 372").is_some());
        h.click(Role::Button, "Page 2").step();
        assert_eq!(h.state().page, 2);
        h.click(Role::Button, "Next page").step();
        assert_eq!(h.state().page, 3);
        h.click(Role::Button, "Previous page").step();
        assert_eq!(h.state().page, 2);
        h.click(Role::Button, "Last page").step();
        assert_eq!(h.state().page, 19);
        assert!(h.get(Role::Button, "Last page").disabled);
        // Looped: Next on the last page goes to the first, and Previous on the first to the last
        h.click(Role::Button, "Next page").step();
        assert_eq!(h.state().page, 1);
        h.click(Role::Button, "Previous page").step();
        assert_eq!(h.state().page, 19);
        h.click(Role::Button, "First page").step();
        assert_eq!(h.state().page, 1);
    }

    #[test]
    fn the_page_field_takes_a_typed_page_and_steps_with_up_and_down() {
        let mut h = harness(Pagination::new(372, 20));
        assert_eq!(h.get(Role::SpinButton, "Page number").value.as_deref(), Some("1"));
        h.focus(Role::SpinButton, "Page number").step();
        h.press(Key::Up).step();
        assert_eq!(h.state().page, 2);
        h.press(Key::Down).press(Key::Down).step();
        assert_eq!(h.state().page, 1);
        h.press(Key::End).type_text("2").step();
        assert_eq!(h.state().page, 12);
        // Past the end is the last page
        h.press(Key::End).type_text("0").step();
        assert_eq!(h.state().page, 19);
    }

    #[test]
    fn first_and_last_show_from_five_pages_and_nothing_shows_for_no_items() {
        let h = harness(Pagination::new(60, 20));
        assert!(h.query(Role::Button, "First page").is_none());
        assert!(h.query(Role::Button, "Next page").is_some());
        let h = harness(Pagination::new(10, 20));
        assert!(h.query(Role::Button, "Next page").is_none());
        assert!(h.query(Role::SpinButton, "Page number").is_none());
        assert!(h.query(Role::Label, "Total: 10").is_some());
        let h = harness(Pagination::new(0, 20));
        assert!(h.query(Role::Label, "Total: 0").is_none());
    }

    #[test]
    fn a_page_size_chosen_is_taken_up_by_every_pagination_offering_it() {
        let mut h = Harness::new_state(|ui, ps: &mut (Pagination, Pagination)| {
            ui.pagination(&mut ps.0);
            ui.push_id("second", |ui| ui.pagination(&mut ps.1));
        }, (Pagination::new(372, 20), Pagination::new(30, 20)));
        h.set_size(vec2(700.0, 400.0));
        h.step();
        // Chosen from the keyboard in the first: 20, then 50
        h.focus(Role::ComboBox, "Items per page").step();
        h.press(Key::Down).step();
        h.step();
        assert_eq!((h.state().0.per_page, h.state().1.per_page), (50, 50));
        assert_eq!(h.state().0.page_count(), 8);
        assert_eq!(h.get(Role::ComboBox, "Items per page").value.as_deref(), Some("50"));
    }

    #[test]
    fn its_buttons_keep_to_one_row_where_they_fit_with_the_total_apart_from_its_label() {
        // (At every width from 330 to 460 points, at Web UI's text size as Task Proxy draws it: placed at the right,
        // rounding never wraps the last button)
        for width in 330..460 {
            let mut p = Pagination::new(372, 20);
            p.max_pages = 3;
            let mut h = Harness::new_state(|ui, p: &mut Pagination| {
                ui.pagination(p);
            }, p);
            h.set_size(vec2(width as f32 + 0.37, 300.0));
            let size = h.ctx().theme.text_size;
            let scaled = h.ctx().theme.scaled(16.0 / size);
            h.ctx().theme = scaled;
            h.step();
            let (first, last) = (h.get(Role::Button, "First page").rect, h.get(Role::Button, "Last page").rect);
            assert_eq!(first.min.y, last.min.y, "at {width}");
            assert!(h.query(Role::Label, "Total: 372").is_some());
        }
    }

}
