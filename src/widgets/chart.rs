//! A bar chart: a bar for each of a few counts (a day, an app), stacked by series when there's more than one, each bar a
//! button that says its numbers to a screen reader and in its tooltip, and a legend naming the series.

use crate::access::Role;
use crate::context::CursorIcon;
use crate::geom::{Color, Rect, vec2};
use crate::ui::{Sense, Ui};

/// A bar of a chart: its name (shown under it when there's room) and its value in each series.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ChartBar {
    pub label: String,
    pub values: Vec<f64>,
}

impl ChartBar {
    pub fn new(label: impl Into<String>, values: Vec<f64>) -> ChartBar {
        ChartBar { label: label.into(), values }
    }

    fn total(&self) -> f64 {
        self.values.iter().filter(|v| v.is_finite() && **v > 0.0).sum()
    }
}

/// Numbers as a person reads them: whole ones with thousands apart, else two places at most.
pub fn chart_number(value: f64) -> String {
    if value.fract().abs() < 1e-9 && value.abs() < 1e15 {
        let digits = format!("{}", value.abs() as u64);
        let mut out = String::new();
        for (i, c) in digits.chars().enumerate() {
            if i > 0 && (digits.len() - i).is_multiple_of(3) {
                out.push(',');
            }
            out.push(c);
        }
        if value < 0.0 && out != "0" { format!("-{out}") } else { out }
    } else {
        let text = format!("{value:.2}").trim_end_matches('0').trim_end_matches('.').to_string();
        // (A tiny negative rounds to nothing: no "-0")
        if text == "-0" { String::from("0") } else { text }
    }
}

impl Ui<'_> {
    /// The colour of series `i`: the theme's accent, then its message colours, then its link.
    pub fn chart_color(&self, i: usize) -> Color {
        let t = self.theme();
        let colors = [t.accent, t.info.border, t.success.border, t.warning.border, t.error.border, t.link];
        colors[i % colors.len()]
    }

    /// A bar chart `height` tall across the width there is: a bar per `bars`, stacked by `series` (named in a legend
    /// when there's more than one), scaled to the tallest. Each bar is a button named "label: total" (and each series'
    /// value) for screen readers and in its tooltip, so its numbers can be read without seeing it. Returns the bar
    /// clicked.
    pub fn bar_chart(&mut self, label: &str, series: &[&str], bars: &[ChartBar], height: f32) -> Option<usize> {
        let chart = self.next_id();
        let width = self.available_width().max(60.0);
        let small = self.theme().small_text_size;
        let (weak, line, text) = (self.theme().weak_text, self.theme().separator, self.theme().text);
        let most = bars.iter().map(ChartBar::total).fold(0.0, f64::max);
        let top = self.layout_text(&chart_number(most), small, None);
        let axis_w = top.size.x + 6.0;
        let label_h = small * 1.4;
        let rect = self.allocate(vec2(width, height + label_h));
        self.access_node(chart, rect, Role::Group, label);
        // (An axis label wider than the chart leaves the plot no width, never less)
        let plot = Rect::from_min_max(rect.min + vec2(axis_w.min(rect.width()), 0.0), vec2(rect.max.x, rect.min.y + height));
        // The axis: the tallest value at the top, a line along the bottom
        self.paint_galley(vec2(rect.min.x, plot.min.y), &top, weak);
        self.paint_rect(Rect::from_min_max(vec2(plot.min.x, plot.max.y - 1.0), plot.max), line, 0.0);
        let mut clicked = None;
        if bars.is_empty() {
            return None;
        }
        let slot = plot.width().max(0.0) / bars.len() as f32;
        let gap = (slot * 0.2).clamp(1.0, 8.0);
        // Names under the bars, as many as fit without touching
        let widest = bars.iter().map(|b| self.layout_text(&b.label, small, None).size.x).fold(0.0, f32::max);
        let every = ((widest + 8.0) / slot).ceil().max(1.0) as usize;
        self.with_access_parent(chart, |ui| {
            for (i, bar) in bars.iter().enumerate() {
                let x = plot.min.x + slot * i as f32;
                let r = Rect::from_min_max(vec2(x + gap / 2.0, plot.min.y), vec2(x + slot - gap / 2.0, plot.max.y - 1.0));
                let id = ui.make_id(("chart-bar", chart, i));
                let resp = ui.interact(r, id, Sense::CLICK);
                let mut bottom = r.max.y;
                for (s, value) in bar.values.iter().enumerate() {
                    if !value.is_finite() || *value <= 0.0 || most <= 0.0 {
                        continue;
                    }
                    let h = (*value / most) as f32 * r.height();
                    let color = ui.chart_color(s);
                    let color = if resp.hovered || resp.has_focus { color } else { color.alpha(0.85) };
                    ui.paint_rect(Rect::from_min_max(vec2(r.min.x, bottom - h), vec2(r.max.x, bottom)), color, 0.0);
                    bottom -= h;
                }
                if resp.hovered {
                    ui.set_cursor_icon(CursorIcon::PointingHand);
                }
                if resp.has_focus {
                    let ring = ui.theme().focus_ring;
                    ui.paint_stroke(r.expand(1.0), ring, 2.0, 2.0);
                }
                if i % every == 0 {
                    let (g, _) = ui.layout_text_fitted(&bar.label, small, slot * every as f32 - 4.0);
                    ui.paint_galley(vec2(x + (slot - g.size.x).max(0.0) / 2.0, plot.max.y + 2.0), &g, text);
                }
                let mut said = format!("{}: {}", bar.label, chart_number(bar.total()));
                if series.len() > 1 {
                    let parts: Vec<String> = series.iter().zip(&bar.values).filter(|(_, v)| **v > 0.0).map(|(s, v)| format!("{s} {}", chart_number(*v))).collect();
                    if !parts.is_empty() {
                        said = format!("{said} ({})", parts.join(", "));
                    }
                }
                ui.access(&resp, Role::Button, &said);
                ui.tooltip(&resp, &said);
                if resp.clicked {
                    clicked = Some(i);
                }
            }
        });
        if series.len() > 1 {
            self.horizontal_wrapped(|ui| {
                for (s, name) in series.iter().enumerate() {
                    let swatch = ui.allocate(vec2(small, small));
                    let color = ui.chart_color(s);
                    ui.paint_rect(swatch, color, 2.0);
                    ui.label(name);
                }
            });
        }
        clicked
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Harness;

    /// A chart narrower than its axis's label draws no bar wider than nothing (they had negative widths).
    #[test]
    fn a_chart_narrower_than_its_axis_draws_no_negative_bars() {
        let mut h = crate::Harness::new(|ui| {
            let bars = [ChartBar::new("a", vec![123456789.0]), ChartBar::new("b", vec![1.0])];
            let _ = ui.bar_chart("tiny", &["n"], &bars, 40.0);
        });
        h.set_size(crate::vec2(20.0, 100.0)).step();
        let quads = &h.output().quads;
        assert!(quads.iter().all(|q| q.rect[2] >= q.rect[0]), "a negative width");
    }

    #[test]
    fn numbers_read_as_people_write_them() {
        assert_eq!(chart_number(0.0), "0");
        assert_eq!(chart_number(1234567.0), "1,234,567");
        assert_eq!(chart_number(-1200.0), "-1,200");
        assert_eq!(chart_number(-1e-12), "0", "no -0");
        assert_eq!(chart_number(-0.001), "0");
        assert_eq!(chart_number(2.5), "2.5");
    }

    #[test]
    fn each_bar_says_its_numbers_and_a_click_says_which() {
        let mut h = Harness::new_state(
            |ui, clicked: &mut Option<usize>| {
                let bars = [ChartBar::new("Mon", vec![3.0, 1.0]), ChartBar::new("Tue", vec![0.0, 2.0])];
                if let Some(i) = ui.bar_chart("Errors by day", &["app", "forms"], &bars, 120.0) {
                    *clicked = Some(i);
                }
            },
            None,
        );
        h.set_size(vec2(400.0, 300.0));
        h.step();
        assert!(h.query(Role::Group, "Errors by day").is_some());
        assert!(h.query(Role::Button, "Mon: 4 (app 3, forms 1)").is_some());
        h.click(Role::Button, "Tue: 2 (forms 2)").step();
        assert_eq!(*h.state(), Some(1));
        // The legend names the series
        assert!(h.query(Role::Label, "forms").is_some());
    }
}
