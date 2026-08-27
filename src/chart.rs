//! Painter-based daily trend charts (fleet level), kept dependency-free:
//! bars, a line, a GitHub-style contribution heatmap, and an isometric
//! "skyline" of the same grid. Everything derives from the summed
//! `fleet_daily` series (see `aggregate::Aggregate`) — granularity is a day
//! because that is what tokscale reports.

use std::collections::BTreeMap;

use chrono::{Datelike, Duration as ChronoDuration, NaiveDate};
use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, Sense, Stroke, Vec2};

use crate::format::{accent, fmt_tokens, hairline};
use crate::record::DayTotal;

const BARS_WINDOW_DAYS: i64 = 30;
const GRID_WINDOW_DAYS: i64 = 366;

/// Which form the trend takes. Persisted per user preference.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ChartKind {
    Bars,
    Line,
    Heatmap,
    Skyline,
}

impl ChartKind {
    pub const ALL: [ChartKind; 4] = [
        ChartKind::Bars,
        ChartKind::Line,
        ChartKind::Heatmap,
        ChartKind::Skyline,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ChartKind::Bars => "柱状",
            ChartKind::Line => "折线",
            ChartKind::Heatmap => "热力图",
            ChartKind::Skyline => "天际线",
        }
    }

    /// Data window in days: compact forms look at a month, calendar-style
    /// forms cover a year like GitHub does.
    pub fn window_days(self) -> i64 {
        match self {
            ChartKind::Bars | ChartKind::Line => BARS_WINDOW_DAYS,
            ChartKind::Heatmap | ChartKind::Skyline => GRID_WINDOW_DAYS,
        }
    }
}

/// A continuous, day-indexed slice of the fleet series (missing days are
/// zeros) ending at `today`, plus the max for scaling.
#[derive(Debug, Clone)]
pub struct TrendData {
    pub slots: Vec<(NaiveDate, DayTotal)>,
    pub peak: i64,
}

impl TrendData {
    pub fn collect(
        daily: &BTreeMap<String, DayTotal>,
        window_days: i64,
        today: NaiveDate,
    ) -> TrendData {
        let start = today - ChronoDuration::days(window_days - 1);
        let mut slots = Vec::with_capacity(window_days.max(0) as usize);
        let mut peak = 0i64;
        for i in 0..window_days {
            let date = start + ChronoDuration::days(i);
            let empty = DayTotal::default();
            let day = daily.get(&format!("{date}")).unwrap_or(&empty);
            peak = peak.max(day.tokens);
            slots.push((date, day.clone()));
        }
        TrendData { slots, peak }
    }

    pub fn is_empty_data(&self) -> bool {
        self.peak == 0
    }
}

/// Entry point: renders the selected chart kind filling the remaining width.
pub fn draw(ui: &mut egui::Ui, kind: ChartKind, data: &TrendData, dark: bool) {
    match kind {
        ChartKind::Bars => draw_bars(ui, data, dark),
        ChartKind::Line => draw_line(ui, data, dark),
        ChartKind::Heatmap => draw_heatmap(ui, data, dark),
        ChartKind::Skyline => draw_skyline(ui, data, dark),
    }
}

// ---------------------------------------------------------------- bars/line

fn draw_bars(ui: &mut egui::Ui, data: &TrendData, dark: bool) {
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 170.0), Sense::hover());
    let painter = ui.painter_at(rect);
    if data.is_empty_data() {
        paint_placeholder(&painter, rect, dark);
        return;
    }
    let n = data.slots.len() as f32;
    let slot = rect.width() / n;
    let bar_w = (slot * 0.72).clamp(2.0, 26.0);
    let usable = rect.height() - 22.0;
    let accent_c = accent(dark);
    let mut hovered_slot = None;
    for (i, (_, day)) in data.slots.iter().enumerate() {
        if day.tokens <= 0 {
            continue;
        }
        let h = (day.tokens as f32 / data.peak as f32 * usable).max(1.0);
        let x0 = rect.left() + i as f32 * slot + (slot - bar_w) * 0.5;
        let bar = Rect::from_min_size(Pos2::new(x0, rect.bottom() - 18.0 - h), Vec2::new(bar_w, h));
        // Taller bars carry more ink: quieter early days keep the band calm.
        let ink = scale(
            accent_c,
            0.4 + 0.6 * day.tokens as f32 / data.peak as f32,
        );
        painter.rect_filled(bar, 2.0, ink);
        if resp.hovered() && rect.contains(resp.hover_pos().unwrap_or(bar.min)) {
            let x = resp.hover_pos().unwrap().x;
            if x >= rect.left() + i as f32 * slot && x < rect.left() + (i as f32 + 1.0) * slot {
                hovered_slot = Some(i);
            }
        }
    }
    paint_axis(&painter, rect, dark, &data.slots);
    if let Some(i) = hovered_slot {
        show_day_tooltip(ui, &data.slots[i].0, &data.slots[i].1, resp.hover_pos(), rect, dark);
    }
}

fn draw_line(ui: &mut egui::Ui, data: &TrendData, dark: bool) {
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 170.0), Sense::hover());
    let painter = ui.painter_at(rect);
    if data.is_empty_data() {
        paint_placeholder(&painter, rect, dark);
        return;
    }
    let n = data.slots.len().saturating_sub(1) as f32;
    let usable = rect.height() - 22.0;
    let step = rect.width() / n as f32;
    let acc = accent(dark);
    let mut hovered_slot = None;
    let cursor = resp.hovered().then(|| resp.hover_pos()).flatten();

    let points: Vec<Pos2> = data
        .slots
        .iter()
        .enumerate()
        .map(|(i, (_, day))| {
            Pos2::new(
                rect.left() + i as f32 * step,
                rect.bottom() - 18.0 - day.tokens as f32 / data.peak as f32 * usable,
            )
        })
        .collect();
    painter.add(egui::Shape::line(
        points.clone(),
        Stroke::new(1.6, acc),
    ));
    for (i, p) in points.iter().enumerate() {
        painter.circle_filled(*p, 1.6, acc);
        if let Some(pos) = cursor {
            if pos.distance_sq(*p) < (step * 0.75_f32).powi(2).min(60.0) {
                hovered_slot = Some(i);
            }
        }
    }
    paint_axis(&painter, rect, dark, &data.slots);
    if let Some(i) = hovered_slot {
        show_day_tooltip(ui, &data.slots[i].0, &data.slots[i].1, resp.hover_pos(), rect, dark);
    }
}

/// Shared baseline + sparse date ticks for the compact charts.
fn paint_axis(painter: &egui::Painter, rect: Rect, dark: bool, slots: &[(NaiveDate, DayTotal)]) {
    painter.line_segment(
        [Pos2::new(rect.left(), rect.bottom() - 17.0), Pos2::new(rect.right(), rect.bottom() - 17.0)],
        Stroke::new(0.5, hairline(dark)),
    );
    let some = |i: usize| slots.get(i).map(|(d, _)| d.format("%m-%d").to_string());
    if let Some(first) = some(0) {
        painter.text(
            Pos2::new(rect.left(), rect.bottom() - 14.0),
            Align2::LEFT_TOP,
            first,
            FontId::monospace(9.0),
            tick_color(dark),
        );
    }
    if let Some(last) = some(slots.len().saturating_sub(1)) {
        painter.text(
            Pos2::new(rect.right(), rect.bottom() - 14.0),
            Align2::RIGHT_TOP,
            last,
            FontId::monospace(9.0),
            tick_color(dark),
        );
    }
}

// ------------------------------------------------------------ heatmap/3d

/// A calendar-aligned cell of the GitHub-style grid: whole weeks starting
/// Sunday, so rows always fall on the same weekday.
struct GridCell<'a> {
    col: usize,
    row: usize,
    date: NaiveDate,
    day: &'a DayTotal,
}

fn build_grid(data: &TrendData) -> (Vec<GridCell<'_>>, usize) {
    let Some(first_date) = data.slots.first().map(|(d, _)| *d) else {
        return (Vec::new(), 0);
    };
    // Rewind to the Sunday on or before the first day.
    let back = first_date.weekday().num_days_from_sunday() as i64;
    let start = first_date - ChronoDuration::days(back);
    let len = (data.slots.last().map(|(d, _)| *d).unwrap_or(start) - start).num_days() as usize + 1;
    let weeks = len.div_ceil(7).max(1);
    let cells: Vec<GridCell<'_>> = (0..len)
        .filter_map(|i| {
            // `start` is already rewound to Sunday, so i maps directly onto
            // the col/row grid.
            let date = start + ChronoDuration::days(i as i64);
            data.slots.iter().find(|(d, _)| *d == date).map(|(_, day)| GridCell {
                col: i / 7,
                row: i % 7,
                date,
                day,
            })
        })
        .collect();
    (cells, weeks)
}

fn draw_heatmap(ui: &mut egui::Ui, data: &TrendData, dark: bool) {
    let (cells, weeks) = build_grid(data);
    if cells.is_empty() {
        let (rect, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 40.0), Sense::hover());
        paint_placeholder(&ui.painter_at(rect), rect, dark);
        return;
    }
    let unit_unit = ((ui.available_width() - 24.0) / weeks as f32).clamp(6.0, 15.0);
    let unit = unit_unit.floor();
    let width = weeks as f32 * unit + 24.0;
    let height = 16.0 + 7.0 * unit + 4.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    let painter = ui.painter_at(rect);
    let origin = Pos2::new(rect.left() + 20.0, rect.top() + 14.0);

    let mut last_month = None;
    for c in cells {
        let pos = Pos2::new(origin.x + c.col as f32 * unit, origin.y + c.row as f32 * unit);
        let level = heat_level(c.day.tokens, data.peak);
        let cell_rect = Rect::from_min_size(pos, Vec2::splat(unit - 2.0));
        painter.rect_filled(cell_rect, 2.0, heat_color(level, dark));
        // Month label on the first Sunday-headed column of each month.
        if c.row == 0 && last_month != Some(c.date.month()) {
            painter.text(
                Pos2::new(pos.x, rect.top()),
                Align2::LEFT_TOP,
                format!("{}月", c.date.month()),
                FontId::proportional(9.0),
                tick_color(dark),
            );
            last_month = Some(c.date.month());
        }
        if resp.hovered()
            && resp.hover_pos().is_some_and(|p| cell_rect.contains(p))
        {
            show_day_tooltip(ui, &c.date, c.day, resp.hover_pos(), rect, dark);
        }
    }
}

fn draw_skyline(ui: &mut egui::Ui, data: &TrendData, dark: bool) {
    let (cells, weeks) = build_grid(data);
    if cells.is_empty() {
        let (rect, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 40.0), Sense::hover());
        paint_placeholder(&ui.painter_at(rect), rect, dark);
        return;
    }
    let rows = 7.0_f32;
    let max_span = weeks as f32 + rows;
    let avail_w = ui.available_width() - 30.0;
    // Tile so the projected footprint fits: horizontal span is span*tw/2.
    let tw = (avail_w / (max_span * 0.5)).clamp(3.0, 11.0);
    let th = tw * 0.55;
    let max_h = 96.0_f32;
    let depth_units = weeks as f32 + rows; // how deep the town goes
    let height = depth_units * th * 0.5 + max_h + 34.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::hover());
    let painter = ui.painter_at(rect);
    // Left-shift accounts for the row dimension pushing tiles to the left.
    let origin = Pos2::new(rect.left() + 12.0 + rows * tw * 0.5, rect.top() + 22.0 + max_h);

    // Paint farthest layers first (smallest col+row are deepest back-left).
    let mut order: Vec<&GridCell<'_>> = cells.iter().collect();
    order.sort_by_key(|c| c.col + c.row);

    let hw = tw * 0.5;
    let hh = th * 0.5;
    let mut hit: Option<(Pos2, NaiveDate, &DayTotal)> = None;

    for c in order {
        let day = c.day;
        let h = if day.tokens > 0 {
            1.5 + day.tokens as f32 / data.peak as f32 * max_h
        } else {
            1.2
        };
        let cx = origin.x + (c.col as f32 - c.row as f32) * hw;
        let cy = origin.y + (c.col as f32 + c.row as f32) * hh - h;
        let level = heat_level(day.tokens, data.peak);
        let base = if day.tokens > 0 { heat_color(level, dark) } else { ground_color(dark) };
        // Visible faces: top diamond, front-left, front-right (front-right is
        // darkest since our "sun" sits upper-left).
        let n = Pos2::new(cx, cy - hh);
        let e = Pos2::new(cx + hw, cy);
        let s = Pos2::new(cx, cy + hh);
        let w = Pos2::new(cx - hw, cy);
        let sb = Pos2::new(cx, cy + hh + h);
        let eb = Pos2::new(cx + hw, cy + h);
        let wb = Pos2::new(cx - hw, cy + h);
        painter.add(egui::Shape::convex_polygon(
            vec![n, e, s, w],
            scale(base, 1.0),
            Stroke::NONE,
        ));
        painter.add(egui::Shape::convex_polygon(
            vec![w, s, sb, wb],
            scale(base, 0.72),
            Stroke::NONE,
        ));
        painter.add(egui::Shape::convex_polygon(
            vec![s, e, eb, sb],
            scale(base, 0.5),
            Stroke::NONE,
        ));
        let bbox = Rect::from_min_max(Pos2::new(cx - hw, cy - hh), Pos2::new(cx + hw, cy + hh + h));
        if resp.hovered() && resp.hover_pos().is_some_and(|p| bbox.contains(p)) {
            // Later cells win: they sit in front of anything they overlap.
            hit = Some((resp.hover_pos().unwrap(), c.date, c.day));
        }
    }

    if !dark {
        painter.rect_filled(
            rect,
            0.0,
            Color32::from_rgba_premultiplied(250, 250, 250, 26),
        );
    }
    if let Some((pos, date, day)) = hit {
        show_day_tooltip(ui, &date, day, Some(pos), rect, dark);
    }
}

// ---------------------------------------------------------------- helpers

/// Usage share → 5-step GitHub-like bucket (0 = empty day).
fn heat_level(tokens: i64, peak: i64) -> u8 {
    if tokens <= 0 || peak <= 0 {
        0
    } else {
        let r = tokens as f32 / peak as f32;
        if r > 0.75 {
            4
        } else if r > 0.5 {
            3
        } else if r > 0.25 {
            2
        } else {
            1
        }
    }
}

fn heat_color(level: u8, dark: bool) -> Color32 {
    match level {
        0 => {
            if dark {
                Color32::from_rgba_premultiplied(255, 255, 255, 16)
            } else {
                Color32::from_rgba_premultiplied(0, 0, 0, 18)
            }
        }
        l @ 1..=4 => scale(accent(dark), match l {
            1 => 0.38,
            2 => 0.62,
            3 => 0.82,
            _ => 1.0,
        }),
        _ => accent(dark),
    }
}

fn ground_color(dark: bool) -> Color32 {
    if dark {
        Color32::from_rgba_premultiplied(255, 255, 255, 13)
    } else {
        Color32::from_rgba_premultiplied(0, 0, 0, 15)
    }
}

/// Multiplies RGB (premultiplied semantics), keeping alpha.
fn scale(c: Color32, f: f32) -> Color32 {
    Color32::from_rgba_premultiplied(
        (c.r() as f32 * f) as u8,
        (c.g() as f32 * f) as u8,
        (c.b() as f32 * f) as u8,
        c.a(),
    )
}

fn tick_color(dark: bool) -> Color32 {
    if dark {
        Color32::from_rgba_premultiplied(255, 255, 255, 130)
    } else {
        Color32::from_rgba_premultiplied(0, 0, 0, 140)
    }
}

fn paint_placeholder(painter: &egui::Painter, rect: Rect, dark: bool) {
    painter.line_segment(
        [Pos2::new(rect.left(), rect.bottom() - 17.0), Pos2::new(rect.right(), rect.bottom() - 17.0)],
        Stroke::new(0.5, hairline(dark)),
    );
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        "暂无每日数据 — 首次扫描完成后出现",
        FontId::proportional(12.0),
        tick_color(dark),
    );
}

/// Small floating card near the pointer: date, tokens, cost.
fn show_day_tooltip(
    ui: &egui::Ui,
    date: &NaiveDate,
    day: &DayTotal,
    at: Option<Pos2>,
    chart_rect: Rect,
    dark: bool,
) {
    let Some(at) = at else { return };
    let painter = ui.painter();
    let lines = [
        format!("{date}"),
        format!("{} tokens", fmt_tokens(day.tokens)),
        format!("${:.2}", day.cost),
    ];
    let font_mono = FontId::monospace(11.0);
    let fg = if dark { Color32::WHITE } else { Color32::BLACK };
    let galleys: Vec<_> = lines
        .iter()
        .map(|l| painter.layout_no_wrap(l.clone(), font_mono.clone(), fg))
        .collect();
    let w = galleys.iter().map(|g| g.size().x).fold(0.0_f32, f32::max) + 12.0;
    let h = galleys.iter().map(|g| g.size().y).sum::<f32>() + 10.0;
    let mut pos = at + Vec2::new(10.0, 12.0);
    if pos.x + w > chart_rect.right() {
        pos.x = at.x - w - 10.0;
    }
    if pos.y + h > chart_rect.bottom() {
        pos.y = at.y - h - 10.0;
    }
    let tip = Rect::from_min_size(pos, Vec2::new(w, h));
    let bg = if dark {
        Color32::from_black_alpha(232)
    } else {
        Color32::from_white_alpha(244)
    };
    painter.rect_filled(tip, 4.0, bg);
    painter.rect_stroke(tip, 4.0, Stroke::new(0.5, hairline(!dark)), egui::StrokeKind::Outside);
    for (i, g) in galleys.into_iter().enumerate() {
        painter.galley(
            Pos2::new(tip.left() + 6.0, tip.top() + 5.0 + i as f32 * 14.0),
            g,
            fg,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(tokens: i64) -> DayTotal {
        DayTotal {
            tokens,
            cost: tokens as f64 / 100.0,
        }
    }

    #[test]
    fn collect_pads_missing_days_and_tracks_peak() {
        let mut daily = BTreeMap::new();
        daily.insert("2026-08-25".to_string(), day(500));
        daily.insert("2026-08-20".to_string(), day(200));
        let today = NaiveDate::from_ymd_opt(2026, 8, 25).unwrap();
        let t = TrendData::collect(&daily, 7, today);
        assert_eq!(t.slots.len(), 7, "continuous day range");
        assert_eq!(t.peak, 500);
        assert_eq!(t.slots.last().unwrap().0, today);
        // First slot is six days back; the zero padding is there.
        assert_eq!(t.slots[0].1.tokens, 0);
        // 2026-08-20 sits one slot after the window start (2026-08-19).
        assert_eq!(t.slots[1].1.tokens, 200);
    }

    #[test]
    fn heat_buckets_follow_github_steps() {
        let peak = 1000;
        assert_eq!(heat_level(0, peak), 0);
        assert_eq!(heat_level(100, peak), 1);
        assert_eq!(heat_level(300, peak), 2);
        assert_eq!(heat_level(600, peak), 3);
        assert_eq!(heat_level(900, peak), 4);
        assert_eq!(heat_level(-5, peak), 0);
        assert_eq!(heat_level(500, 0), 0, "all-zero series stays quiet");
    }

    #[test]
    fn grid_aligns_columns_to_sunday() {
        let mut daily = BTreeMap::new();
        daily.insert("2026-01-01".to_string(), day(100)); // a Thursday
        let today = NaiveDate::from_ymd_opt(2026, 1, 7).unwrap(); // Wednesday
        let data = TrendData::collect(&daily, 7, today);
        let (cells, weeks) = build_grid(&data);
        assert_eq!(weeks, 2, "a 7-day run crossing the week boundary");
        // Thursday 2026-01-01 lands on row 4 (Sun=0).
        let thu = cells.iter().find(|c| c.date == today - ChronoDuration::days(6)).unwrap();
        assert_eq!(thu.row, 4);
        assert_eq!(thu.col, 0);
        // Wednesday 2026-01-07 lands on row 3 of the second column.
        let wed = cells.iter().find(|c| c.date == today).unwrap();
        assert_eq!(wed.row, 3);
        assert_eq!(wed.col, 1);
    }

    #[test]
    fn window_sizes_match_chart_kinds() {
        assert_eq!(ChartKind::Bars.window_days(), 30);
        assert_eq!(ChartKind::Line.window_days(), 30);
        assert_eq!(ChartKind::Heatmap.window_days(), 366);
        assert_eq!(ChartKind::Skyline.window_days(), 366);
    }
}
