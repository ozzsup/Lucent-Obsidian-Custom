//! Clock with a month-only flyout. World clocks remain available as a separate widget.
use chrono::Timelike;
use lucent_render::{Quad, Rgba};

use super::format;
use super::ui::{Ui, glyph, text_w};
use super::{Cx, DockWidget, Span, option_choice};
use crate::ui::paint::Align;
use crate::ui::theme::ink_on;

pub fn make(id: &str) -> Option<Box<dyn DockWidget>> {
    match id {
        "clock" => Some(Box::new(Clock { month: None, selected: None })),
        "world-clocks" => Some(Box::new(WorldClocks)),
        _ => None,
    }
}

const DEFAULT_ZONES: [(&str, &str); 3] = [("NYC", "America/New_York"), ("LDN", "Europe/London"), ("TYO", "Asia/Tokyo")];

/// Seconds to the next wall-clock minute.
pub(super) fn to_next_minute(cx: &Cx) -> f32 {
    60.0 - cx.now.second() as f32 - cx.now.nanosecond().min(999_999_999) as f32 / 1e9 + 0.02
}

fn to_next_second(cx: &Cx) -> f32 {
    1.0 - cx.now.nanosecond().min(999_999_999) as f32 / 1e9 + 0.01
}

/// The settings' world clocks (or the default three), as (label, zone).
fn zones(cx: &Cx) -> Vec<(String, String)> {
    if cx.settings.world_clocks.is_empty() {
        DEFAULT_ZONES.iter().map(|(l, z)| (l.to_string(), z.to_string())).collect()
    } else {
        cx.settings.world_clocks.iter().map(|c| (c.label.clone(), c.time_zone.clone())).collect()
    }
}

/// Wall time in `zone` (None: not an IANA zone).
fn in_zone(cx: &Cx, zone: &str) -> Option<chrono::NaiveDateTime> {
    if zone == "UTC" {
        return Some(cx.now.naive_utc());
    }
    let tz: chrono_tz::Tz = zone.parse().ok()?;
    Some(cx.now.with_timezone(&tz).naive_local())
}

/// A round stroke from `len0` to `len1` px along `angle` (degrees, clockwise from 12), as a row of discs: quads have
/// no rotation, and overlapping round dots read as an anti-aliased line.
fn hand(ui: &mut Ui, c: (f32, f32), angle: f32, len0: f32, len1: f32, width: f32, color: Rgba) {
    let (s, k) = angle.to_radians().sin_cos();
    let mut t = len0;
    while t <= len1 {
        let (x, y) = (c.0 + s * t, c.1 - k * t);
        ui.quad(Quad::new(x - width / 2.0, y - width / 2.0, width, width, color).radius(width / 2.0));
        t += (width * 0.45).max(0.6);
    }
}

/// World Clocks dial: the face distinguishes day and night within the dock palette.
pub fn small_dial(ui: &mut Ui, c: (f32, f32), size: f32, t: chrono::NaiveDateTime) {
    let night = !(6..18).contains(&t.hour());
    let r = size / 2.0;
    let theme = ui.t();
    let face = if night { theme.track } else { theme.card_hover };
    let (ink, accent) = (theme.text, theme.accent);
    ui.quad(Quad::new(c.0 - r, c.1 - r, size, size, face).radius(r));
    let (h, m) = (t.hour() as f32, t.minute() as f32);
    hand(ui, c, ((h % 12.0) + m / 60.0) * 30.0, 0.0, r * 0.5, 1.8, ink);
    hand(ui, c, m * 6.0, 0.0, r * 0.75, 1.3, ink);
    ui.quad(Quad::new(c.0 - 1.4, c.1 - 1.4, 2.8, 2.8, accent).radius(1.4));
}

struct Clock {
    /// First day of the month the flyout's calendar shows (None = this month).
    month: Option<chrono::NaiveDate>,
    /// The selected day is only highlighted. No agenda is fetched.
    selected: Option<chrono::NaiveDate>,
}

/// Whether the clock tile shows seconds: per-widget override ("on" / "off") wins, else the global setting.
fn show_seconds(cx: &Cx) -> bool {
    match cx.opt("seconds") {
        Some("on") => true,
        Some("off") => false,
        _ => cx.settings.show_seconds,
    }
}

impl DockWidget for Clock {
    fn tile(&mut self, ui: &mut Ui, r: [f32; 4], span: Span) {
        let cx = ui.cx;
        if ui.card(r, true) {
            ui.toggle_flyout = true;
        }
        let cy = r[1] + r[3] / 2.0;
        let one = span == Span::One;
        let with_secs = show_seconds(cx);
        let time = if with_secs {
            format::time_with_seconds(cx.lang, &cx.settings.time_format, &cx.now)
        } else {
            format::time(cx.lang, &cx.settings.time_format, &cx.now)
        };
        let mut big = if one { cx.size.font } else { cx.size.font + 4.0 };
        if one && with_secs {
            let max_w = (r[2] - 8.0).max(1.0);
            let w = text_w(ui.m, &time, big, 600);
            if w > max_w {
                big = (big * (max_w / w)).max(9.0);
            }
        }
        let small = cx.size.small;
        let today = cx.now.date_naive();
        let date = format::ordered_date(&cx.settings.date_format, today).unwrap_or_else(|| if one { format::numeric_date(cx.lang, today) } else { format::medium_date(cx.lang, today) });
        // A side bar's tile fits no year.
        let date = if cx.settings.side() { format::without_year(&date, chrono::Datelike::year(&today)) } else { date };
        let gap = 1.0;
        let top = cy - (big * 1.2 + small * 1.2 + gap) / 2.0;
        ui.label_ltr(&time, big, 600, r[0] + 4.0, r[2] - 8.0, top + big * 0.6, Align::Center, cx.theme.text);
        ui.label(&date, small, 400, r[0] + 4.0, r[2] - 8.0, top + big * 1.2 + gap + small * 0.6, Align::Center, cx.theme.muted);
    }

    fn flyout_width(&self, _cx: &Cx) -> Option<f32> {
        Some(316.0)
    }

    fn flyout(&mut self, ui: &mut Ui, r: [f32; 4]) -> f32 {
        let cx = ui.cx;
        let (text_c, muted, faint, accent) = (cx.theme.text, cx.theme.muted, cx.theme.faint, cx.theme.accent);
        let now = cx.now;
        let mut y = r[1];
        // Month calendar, Windows' clock flyout way: today in the accent, arrows step months.
        {
            use chrono::Datelike;
            let today = now.date_naive();
            let this = today.with_day(1).unwrap_or(today);
            let month = self.month.unwrap_or(this);
            let cy = y + 12.0;
            ui.label(&capitalize(&format::month_year(cx.lang, month.year(), month.month())), 13.0, 700, ui.at(r, 0.0, r[2] - 60.0), r[2] - 60.0, cy, Align::Start, text_c);
            let (prev, next) = if cx.rtl { (glyph::CHEVRON_RIGHT, glyph::CHEVRON_LEFT) } else { (glyph::CHEVRON_LEFT, glyph::CHEVRON_RIGHT) };
            if ui.icon_button([ui.at(r, r[2] - 56.0, 24.0), cy - crate::widgets::ls(12.0), 24.0, 24.0], prev, 11.0, text_c, None) {
                self.month = Some(super::calendar::add_months(month, -1)).filter(|m| *m != this);
            }
            if ui.icon_button([ui.at(r, r[2] - 24.0, 24.0), cy - crate::widgets::ls(12.0), 24.0, 24.0], next, 11.0, text_c, None) {
                self.month = Some(super::calendar::add_months(month, 1)).filter(|m| *m != this);
            }
            y += 30.0;
            let week_start = format::first_weekday(cx.lang);
            let cw = r[2] / 7.0;
            for i in 0..7u32 {
                let name: String = format::weekday_short(cx.lang, (week_start + i) % 7).replace('.', "").chars().take(2).collect();
                ui.label(&name, 10.5, 600, ui.at(r, i as f32 * cw, cw), cw, y + 6.0, Align::Center, muted);
            }
            y += 18.0;
            let days = super::calendar::month_grid(month, week_start);
            for (k, day) in days.iter().enumerate() {
                let (row, col) = ((k / 7) as f32, (k % 7) as f32);
                let x = ui.at(r, col * cw, cw);
                let c = (x + cw / 2.0, y + row * 34.0 + 15.0);
                let in_month = day.month() == month.month();
                let cell = [c.0 - 14.0, c.1 - 14.0, 28.0, 28.0];
                if *day == today {
                    ui.quad(Quad::new(cell[0], cell[1], 28.0, 28.0, accent).radius(14.0));
                } else if ui.hovered(cell) {
                    ui.quad(Quad::new(cell[0], cell[1], 28.0, 28.0, cx.theme.card_hover).radius(14.0));
                }
                if self.selected == Some(*day) {
                    ui.quad(Quad::new(cell[0], cell[1], 28.0, 28.0, [0.0; 4]).radius(14.0).border(1.5, if *day == today { [1.0; 4] } else { accent }));
                }
                let ink = if *day == today { ink_on(accent) } else if in_month { text_c } else { faint };
                ui.label_ltr(&day.day().to_string(), 12.0, if *day == today { 700 } else { 400 }, x, cw, c.1, Align::Center, ink);
                if ui.clicked(cell) {
                    self.selected = (self.selected != Some(*day)).then_some(*day);
                }
            }
            y += (days.len() / 7) as f32 * 34.0 + 8.0;
        }
        y - r[1]
    }

    fn options(&mut self, ui: &mut Ui, r: [f32; 4]) -> f32 {
        let cx = ui.cx;
        let now = cx.opt("seconds").unwrap_or("auto");
        option_choice(
            ui,
            r,
            r[1],
            "seconds",
            cx.t("wopt.seconds"),
            &[("auto", cx.t("settings.timeAuto")), ("off", cx.t("switch.off")), ("on", cx.t("switch.on"))],
            now,
        )
    }

    fn tick(&self, cx: &Cx, _open: bool) -> Option<f32> {
        // Only redraw when the visible time changes.
        if show_seconds(cx) { Some(to_next_second(cx)) } else { Some(to_next_minute(cx)) }
    }
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    c.next().map_or_else(String::new, |f| f.to_uppercase().collect::<String>() + c.as_str())
}

/// One to three time zones with a small analog face each.
struct WorldClocks;

impl DockWidget for WorldClocks {
    fn tile(&mut self, ui: &mut Ui, r: [f32; 4], span: Span) {
        let cx = ui.cx;
        ui.card(r, false);
        let n = match span {
            Span::One => 1,
            Span::Two => 2,
            _ => 3,
        };
        let clocks: Vec<_> = zones(cx).into_iter().take(n).collect();
        let cy = r[1] + r[3] / 2.0;
        let small = cx.size.small;
        let cell = (r[2] - 8.0) / clocks.len().max(1) as f32;
        for (i, (label, zone)) in clocks.iter().enumerate() {
            let x = ui.at([r[0] + 4.0, r[1], r[2] - 8.0, r[3]], i as f32 * cell, cell);
            let t = in_zone(cx, zone);
            let time = t.map_or_else(|| cx.t("worldClocks.badZone").to_string(), |t| format::time(cx.lang, &cx.settings.time_format, &t));
            let tw = text_w(ui.m, label, small, 600).max(text_w(ui.m, &time, small, 400)).min(cell - 30.0);
            let total = if t.is_some() { 22.0 + 6.0 + tw } else { tw };
            let x0 = x + (cell - total) / 2.0;
            let (dial_x, text_x) = if cx.rtl { (x0 + total - 11.0, x0) } else { (x0 + 11.0, x0 + 28.0) };
            if let Some(t) = t {
                small_dial(ui, (dial_x, cy), 22.0, t);
            }
            let tx = if t.is_some() { text_x } else { x0 };
            ui.label(label, small, 600, tx, tw + 1.0, cy - small * 0.6, Align::Start, cx.theme.text);
            ui.label_ltr(&time, small, 400, tx, tw + 1.0, cy + small * 0.6, if cx.rtl { Align::End } else { Align::Start }, cx.theme.muted);
        }
    }

    fn tick(&self, cx: &Cx, _open: bool) -> Option<f32> {
        Some(to_next_minute(cx))
    }
}
