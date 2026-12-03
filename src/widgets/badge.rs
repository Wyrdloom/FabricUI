//! Badges: a count in a pill at a widget's corner (unread messages on a button, alerts on a tab).

use crate::access::Role;
use crate::context::Id;
use crate::geom::{Rect, vec2};
use crate::ui::{Response, Ui};

/// A count as a badge shows it: "99+" past `max`, nothing at 0.
fn badge_text(count: u32, max: u32) -> Option<String> {
    match count {
        0 => None,
        n if n > max => Some(format!("{max}+")),
        n => Some(n.to_string()),
    }
}

impl Ui<'_> {
    /// `count` in a pill at the top right corner of `response`'s widget: "99+" past 99, nothing
    /// at 0. A screen reader reads the count as part of the widget's description. Call it after
    /// the widget, each frame.
    pub fn badge(&mut self, response: &Response, count: u32) {
        self.badge_max(response, count, 99)
    }

    /// `badge`, showing "`max`+" past `max`.
    pub fn badge_max(&mut self, response: &Response, count: u32, max: u32) {
        self.badge_at(response.id, response.rect, count, max);
    }

    /// `badge` on the widget with `role` and `label` drawn this frame (a tab of `tabs`, which
    /// gives one response for them all). Nothing when there's none.
    pub fn badge_on(&mut self, role: Role, label: &str, count: u32) {
        let found = self.ctx.access.nodes().iter().rev().find(|n| n.role == role && n.label == label).map(|n| (n.id, n.rect));
        if let Some((id, rect)) = found {
            self.badge_at(id, rect, count, 99);
        }
    }

    fn badge_at(&mut self, id: Id, rect: Rect, count: u32, max: u32) {
        let Some(text) = badge_text(count, max) else { return };
        if let Some(n) = self.ctx.access.get_mut(id) {
            n.description = Some(match n.description.take() {
                Some(d) if !d.is_empty() => format!("{d}, {text}"),
                _ => text.clone(),
            });
        }
        let theme = self.theme().clone();
        let g = self.layout_text(&text, theme.small_text_size - 1.0, None);
        let h = (g.size.y + 2.0).max(14.0);
        let w = (g.size.x + 8.0).max(h);
        // (Over the corner, half outside it, as badges on the web are)
        let pill = Rect::from_min_size(vec2(rect.max.x - w * 0.6, rect.min.y - h * 0.4), vec2(w, h));
        if !rect.intersect(&self.clip).is_positive() {
            // (Scrolled out of view with its widget)
            return;
        }
        // (Drawn in this UI's clip, the scroll area or pane the widget is in, not the widget's
        // own rect: it may stick out of its widget, but never out of what holds it, or it would
        // cover what's beside a scroll area)
        self.paint_rect(pill.expand(1.0), theme.badge.border, h * 0.5 + 1.0);
        self.paint_rect(pill, theme.badge.bg, h * 0.5);
        self.paint_galley(pill.center() - g.size * 0.5, &g, theme.badge.text);
    }
}

#[cfg(test)]
mod tests {
    use super::badge_text;
    use crate::access::Role;
    use crate::harness::Harness;

    #[test]
    fn a_count_shows_up_to_its_limit_and_not_at_zero() {
        assert_eq!(badge_text(0, 99), None);
        assert_eq!(badge_text(7, 99).as_deref(), Some("7"));
        assert_eq!(badge_text(99, 99).as_deref(), Some("99"));
        assert_eq!(badge_text(100, 99).as_deref(), Some("99+"));
        assert_eq!(badge_text(12, 9).as_deref(), Some("9+"));
    }

    #[test]
    fn a_screen_reader_hears_the_count_on_buttons_and_tabs() {
        let mut h = Harness::new_state(
            |ui, count: &mut u32| {
                let r = ui.button("Inbox");
                ui.tooltip(&r, "Messages");
                ui.badge(&r, *count);
                let mut tab = 0;
                ui.tabs(&mut tab, &["Terminals", "Alerts"]);
                ui.badge_on(Role::Tab, "Alerts", *count);
            },
            0,
        );
        assert_eq!(h.get(Role::Button, "Inbox").description.as_deref(), Some("Messages"), "no count at 0");
        assert_eq!(h.get(Role::Tab, "Alerts").description, None);
        *h.state_mut() = 3;
        h.step();
        assert_eq!(h.get(Role::Button, "Inbox").description.as_deref(), Some("Messages, 3"));
        assert_eq!(h.get(Role::Tab, "Alerts").description.as_deref(), Some("3"));
        *h.state_mut() = 250;
        h.step();
        assert_eq!(h.get(Role::Tab, "Alerts").description.as_deref(), Some("99+"));
    }

    #[test]
    fn a_badge_in_a_scroll_area_stays_inside_it() {
        let mut h = Harness::new(|ui| {
            ui.label("Above");
            ui.scroll_area("s", 100.0, |ui| {
                // (At the top of the view, so its badge sticks out above it)
                let r = ui.button("Inbox");
                ui.badge(&r, 5);
                ui.add_space(200.0);
            });
            ui.label("Below");
        });
        h.step();
        let view = h.get(Role::ScrollView, "").rect;
        let button = h.get(Role::Button, "Inbox").rect;
        assert!(button.min.y <= view.min.y + 8.0, "the button is at the top of the view");
        // Everything is drawn in the window's clip (from its top) or within the scroll area's,
        // never in one stretched past the scroll area to fit the badge
        let clips: Vec<_> = h.output().cmds.iter().map(|c| c.clip).collect();
        assert!(clips.contains(&view), "the scroll area's content is drawn in its clip: {clips:?}");
        for c in &clips {
            let window = c.min.y <= 0.0;
            let in_view = c.min.y >= view.min.y && c.max.y <= view.max.y && c.min.x >= view.min.x && c.max.x <= view.max.x;
            assert!(window || in_view, "{c:?} is outside {view:?}");
        }
    }
}
