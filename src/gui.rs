//! egui desktop GUI: fleet viewer with a background scan thread, so a slow
//! tokscale scan never freezes the window. Reuses the whole data pipeline
//! (scan → persist → aggregate) that the TUI drives on its event loop.

use std::collections::BTreeMap;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use eframe::egui;
use egui_extras::{Column, TableBuilder};

use crate::aggregate::{aggregate_records, Aggregate, DeviceRow, FleetPeriods};
use crate::chart::{self, ChartKind};
use crate::config::Config;
use crate::format::{accent, age_str, fmt_tokens, hairline, hover_wash, ERROR_RED};
use crate::record::Period;
use crate::scan::collect_device_record;
use crate::store;

/// Storage keys for persisted preferences.
const THEME_KEY: &str = "theme_dark";
const CHART_KEY: &str = "chart_kind";

/// One finished scan pass: the aggregate to render plus a status line, or
/// the failure text (the previous aggregate stays on screen).
type ScanPayload = Result<(Aggregate, String), String>;

/// App background, shared by the theme function and the panel frames so the
/// docked bars and the central area stay seamless in both themes.
fn fill_panel(dark: bool) -> egui::Color32 {
    if dark {
        egui::Color32::from_rgb(24, 26, 29)
    } else {
        egui::Color32::from_rgb(249, 249, 248)
    }
}

/// Single source of visual truth: the stock dark/light visuals re-skinned to
/// the quiet near-monochrome + single-accent language. Building BOTH themes
/// here is what keeps light mode a first-class citizen instead of an
/// afterthought of hard-coded greys.
fn apply_theme(ctx: &egui::Context, dark: bool) {
    let mut v = if dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    let acc = accent(dark);
    v.panel_fill = fill_panel(dark);
    v.window_fill = fill_panel(dark);
    v.faint_bg_color = if dark {
        egui::Color32::from_rgb(31, 34, 38)
    } else {
        egui::Color32::from_rgb(240, 240, 237)
    };
    v.extreme_bg_color = if dark {
        egui::Color32::from_rgb(16, 17, 19)
    } else {
        egui::Color32::WHITE
    };
    v.selection.bg_fill = acc.linear_multiply(0.35);
    v.selection.stroke = egui::Stroke::new(1.0, acc);
    let radius = egui::CornerRadius::same(4);
    for w in [
        &mut v.widgets.noninteractive,
        &mut v.widgets.inactive,
        &mut v.widgets.hovered,
        &mut v.widgets.active,
        &mut v.widgets.open,
    ] {
        w.corner_radius = radius;
    }
    // Flat controls: quiet at rest, gentle wash + hairline on hover, faint
    // sink when pressed. Applies to buttons and segmented toggles alike.
    v.widgets.inactive.weak_bg_fill = egui::Color32::TRANSPARENT;
    v.widgets.hovered.weak_bg_fill = hover_wash(dark);
    v.widgets.hovered.bg_stroke = egui::Stroke::new(1.0, hairline(dark));
    v.widgets.active.weak_bg_fill = v.faint_bg_color;
    v.popup_shadow = Default::default();
    v.window_shadow = Default::default();
    ctx.set_visuals(v);
}

enum ScanMsg {
    Done(ScanPayload),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum View {
    Hosts,
    Clients,
    Models,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PeriodKey {
    Today,
    Month,
    AllTime,
}

impl PeriodKey {
    fn label(self) -> &'static str {
        match self {
            PeriodKey::Today => "今天",
            PeriodKey::Month => "本月",
            PeriodKey::AllTime => "全部",
        }
    }
}

pub struct GuiApp {
    cfg: Config,
    interval: Duration,
    aggregate: Option<Aggregate>,
    view: View,
    period: PeriodKey,
    status: String,
    status_is_error: bool,
    next_scan_at: Instant,
    scanning: bool,
    dark: bool,
    chart_kind: ChartKind,
    tx: Sender<ScanMsg>,
    rx: Receiver<ScanMsg>,
}

impl GuiApp {
    fn new(cfg: Config, interval_secs: u64, dark: bool, chart_kind: ChartKind) -> Self {
        let (tx, rx) = mpsc::channel();
        GuiApp {
            cfg,
            interval: Duration::from_secs(interval_secs),
            aggregate: None,
            view: View::Hosts,
            period: PeriodKey::Today,
            status: "初始化…".to_string(),
            status_is_error: false,
            next_scan_at: Instant::now(),
            scanning: false,
            dark,
            chart_kind,
            tx,
            rx,
        }
    }

    /// Spawns one background scan; ignored while a scan is already running.
    fn start_scan(&mut self) {
        if self.scanning {
            return;
        }
        self.scanning = true;
        self.status = "扫描中…".to_string();
        self.status_is_error = false;
        let cfg = self.cfg.clone();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(ScanMsg::Done(run_scan_pass(&cfg)));
        });
    }

    /// Applies one finished scan result (unit-testable without a UI).
    fn apply_scan_result(&mut self, payload: ScanPayload) {
        self.scanning = false;
        self.next_scan_at = Instant::now() + self.interval;
        match payload {
            Ok((aggregate, status)) => {
                self.aggregate = Some(aggregate);
                self.status = status;
                self.status_is_error = false;
            }
            Err(err) => {
                self.status = err;
                self.status_is_error = true;
            }
        }
    }
}

impl eframe::App for GuiApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        while let Ok(ScanMsg::Done(payload)) = self.rx.try_recv() {
            self.apply_scan_result(payload);
        }
        if !self.scanning && Instant::now() >= self.next_scan_at {
            self.start_scan();
        }
        // Keeps the countdown and the periodic scan ticking even without input.
        ui.ctx().request_repaint_after(Duration::from_secs(1));
        // Theme is applied from one place every frame; set_visuals only
        // commits when the style actually changed.
        apply_theme(ui.ctx(), self.dark);
        self.draw_ui(ui);
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        eframe::set_value(storage, THEME_KEY, &self.dark);
        eframe::set_value(storage, CHART_KEY, &self.chart_kind);
    }
}

impl GuiApp {
    fn draw_ui(&mut self, ui: &mut egui::Ui) {
        // Docked chrome: brand header on top, live status bar at the bottom,
        // everything else flows through the central panel. One shared bar
        // frame keeps both strips seamless with the themed background.
        let bar_frame = egui::Frame::new()
            .fill(fill_panel(self.dark))
            .inner_margin(egui::Margin { left: 18, right: 18, top: 10, bottom: 8 });
        egui::Panel::top("tokenmon_header")
            .frame(bar_frame)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("tokenmon").size(19.0).strong());
                    ui.label(
                        egui::RichText::new(format!(
                            "{} · host={} · platform={}",
                            crate::record::device_id_from_hostname(&self.cfg.hostname),
                            self.cfg.hostname,
                            self.cfg.platform
                        ))
                        .weak(),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let theme_label = if self.dark { "浅色" } else { "深色" };
                        if ui.button(theme_label).on_hover_text("切换界面主题").clicked() {
                            self.dark = !self.dark;
                        }
                        if self.scanning {
                            ui.spinner();
                        } else if ui.button("立即扫描").clicked() {
                            self.start_scan();
                        }
                    });
                });
            });

        egui::Panel::bottom("tokenmon_status")
            .frame(bar_frame)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let dot = if self.status_is_error {
                        ERROR_RED
                    } else {
                        accent(self.dark)
                    };
                    ui.label(egui::RichText::new("●").size(10.0).color(dot));
                    if self.status_is_error {
                        ui.label(egui::RichText::new(&self.status).color(ERROR_RED));
                    } else {
                        ui.label(egui::RichText::new(&self.status).weak());
                    }
                    let countdown = self
                        .next_scan_at
                        .saturating_duration_since(Instant::now())
                        .as_secs();
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            egui::RichText::new(format!("下次扫描 {countdown}s")).weak(),
                        );
                    });
                });
            });

        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(fill_panel(self.dark))
                    .inner_margin(egui::Margin { left: 18, right: 18, top: 12, bottom: 12 }),
            )
            .show(ui, |ui| {
                match &self.aggregate {
                    Some(agg) => self.summary_band(ui, agg),
                    None => {
                        ui.label(egui::RichText::new("首次扫描进行中…").weak());
                    }
                }
                ui.add_space(8.0);

                // Trend section: needs &mut chart_kind and a shared borrow of
                // the aggregate at once, so split the field borrows instead of
                // routing through a method that would hold both on `self`.
                if let GuiApp {
                    aggregate: Some(agg),
                    chart_kind,
                    dark,
                    ..
                } = self
                {
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new("每日趋势").weak());
                        for kind in ChartKind::ALL {
                            ui.selectable_value(chart_kind, kind, kind.label());
                        }
                    });
                    let data = chart::TrendData::collect(
                        &agg.fleet_daily,
                        chart_kind.window_days(),
                        chrono::Local::now().date_naive(),
                    );
                    chart::draw(ui, *chart_kind, &data, *dark);
                }
                ui.add_space(4.0);

                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.view, View::Hosts, "主机");
                    ui.selectable_value(&mut self.view, View::Clients, "按客户端");
                    ui.selectable_value(&mut self.view, View::Models, "按模型");
                    ui.separator();
                    ui.selectable_value(&mut self.period, PeriodKey::Today, PeriodKey::Today.label());
                    ui.selectable_value(&mut self.period, PeriodKey::Month, PeriodKey::Month.label());
                    ui.selectable_value(&mut self.period, PeriodKey::AllTime, PeriodKey::AllTime.label());
                });
                ui.add_space(6.0);

                match &self.aggregate {
                    Some(agg) => match self.view {
                        View::Hosts => self.hosts_table(ui, agg),
                        View::Clients => self.keys_table(ui, agg, false),
                        View::Models => self.keys_table(ui, agg, true),
                    },
                    None => {
                        ui.label(
                            egui::RichText::new(
                                "未找到设备记录 — 等待首次扫描完成，或先运行 `tokenmon collect --once`",
                            )
                            .weak(),
                        );
                    }
                }
            });
    }

    /// Statistics strip: three columns separated by short hairlines, and the
    /// today column carries a small accent tick on its left edge. The guide
    /// lines are painted *after* the content, sized to the measured strip —
    /// painting inside the column callbacks would run them down the whole
    /// panel (the child regions report the panel's leftover height there).
    fn summary_band(&self, ui: &mut egui::Ui, agg: &Aggregate) {
        let t = &agg.totals;
        let cards = [
            ("今天", t.today.total_tokens, t.today.cost_usd),
            ("本月", t.month.total_tokens, t.month.cost_usd),
            ("全部", t.all_time.total_tokens, t.all_time.cost_usd),
        ];
        let dark = self.dark;
        let top = ui.cursor().top();
        let left = ui.min_rect().left();
        let width = ui.available_width();
        ui.columns(3, |cols| {
            for (i, (col, (label, tokens, cost))) in cols.iter_mut().zip(cards).enumerate() {
                if i == 0 {
                    col.add_space(6.0);
                }
                col.vertical(|ui| {
                    ui.add_space(2.0);
                    ui.label(egui::RichText::new(label).weak());
                    ui.add_space(2.0);
                    ui.label(
                        egui::RichText::new(fmt_tokens(tokens))
                            .monospace()
                            .size(24.0)
                            .strong(),
                    );
                    ui.add_space(2.0);
                    ui.label(
                        egui::RichText::new(format!("${cost:.2}"))
                            .monospace()
                            .color(accent(dark)),
                    );
                });
            }
        });
        let bottom = ui.min_rect().bottom().max(top);
        let painter = ui.painter();
        for f in [1.0_f32, 2.0] {
            let x = left + width * f / 3.0;
            painter.line_segment(
                [egui::pos2(x, top), egui::pos2(x, bottom)],
                egui::Stroke::new(1.0, hairline(dark)),
            );
        }
        painter.line_segment(
            [egui::pos2(left + 1.5, top + 2.0), egui::pos2(left + 1.5, bottom - 2.0)],
            egui::Stroke::new(2.0, accent(dark)),
        );
    }

    fn hosts_table(&self, ui: &mut egui::Ui, agg: &Aggregate) {
        let now_ms = chrono::Utc::now().timestamp_millis();
        let rows = host_rows(agg, self.period, now_ms);
        let dark = self.dark;
        TableBuilder::new(ui)
            .vscroll(true)
            .column(Column::initial(220.0).at_least(140.0))
            .column(Column::initial(140.0).at_least(90.0))
            .column(Column::initial(130.0).at_least(90.0))
            .column(Column::initial(110.0).at_least(80.0))
            .header(24.0, |mut header| {
                header.col(|ui| header_cell(ui, "主机"));
                header.col(|ui| right_aligned(ui, "tokens"));
                header.col(|ui| right_aligned(ui, "cost"));
                header.col(|ui| header_cell(ui, "更新于"));
            })
            .body(|mut body| {
                for row in &rows {
                    body.row(22.0, |mut r| {
                        r.col(|ui| {
                            styled_cell(ui, dark, |ui| {
                                if row.expired {
                                    ui.weak(&row.name);
                                } else {
                                    ui.label(&row.name);
                                }
                            });
                        });
                        r.col(|ui| styled_cell(ui, dark, |ui| right_aligned(ui, &row.tokens)));
                        r.col(|ui| styled_cell(ui, dark, |ui| right_aligned(ui, &row.cost)));
                        r.col(|ui| {
                            styled_cell(ui, dark, |ui| {
                                ui.label(egui::RichText::new(&row.age).weak());
                            });
                        });
                    });
                }
            });
    }

    fn keys_table(&self, ui: &mut egui::Ui, agg: &Aggregate, show_cost: bool) {
        let rows = if self.view == View::Clients {
            client_rows(agg, self.period)
        } else {
            model_rows(agg, self.period)
        };
        let title = if self.view == View::Clients { "客户端" } else { "模型" };
        let dark = self.dark;
        let mut builder = TableBuilder::new(ui)
            .vscroll(true)
            .column(Column::initial(220.0).at_least(140.0))
            .column(Column::initial(140.0).at_least(90.0));
        if show_cost {
            builder = builder.column(Column::initial(130.0).at_least(90.0));
        }
        builder = builder.column(Column::initial(90.0).at_least(60.0));
        builder
            .header(24.0, |mut header| {
                header.col(|ui| header_cell(ui, title));
                header.col(|ui| right_aligned(ui, "tokens"));
                if show_cost {
                    header.col(|ui| right_aligned(ui, "cost"));
                }
                header.col(|ui| right_aligned(ui, "占比"));
            })
            .body(|mut body| {
                for row in &rows {
                    body.row(22.0, |mut r| {
                        r.col(|ui| styled_cell(ui, dark, |ui| { ui.label(&row.key); }));
                        r.col(|ui| styled_cell(ui, dark, |ui| right_aligned(ui, &row.tokens)));
                        if show_cost {
                            r.col(|ui| {
                                styled_cell(ui, dark, |ui| {
                                    right_aligned(ui, row.cost.as_deref().unwrap_or(""))
                                });
                            });
                        }
                        r.col(|ui| styled_cell(ui, dark, |ui| right_aligned(ui, &row.share)));
                    });
                }
            });
    }
}

/// Muted column caption: headers stay quiet, the data speaks.
fn header_cell(ui: &mut egui::Ui, text: &str) {
    ui.label(egui::RichText::new(text).weak());
}

/// Draws one table cell in the quiet style: a hover wash when the pointer is
/// anywhere over this row cell, and a bottom hairline. Adjacent cells paint
/// matching segments at the same y, which joins into a full-width separator.
/// The wash/line go down first so they sit behind the content.
fn styled_cell<F>(ui: &mut egui::Ui, dark: bool, draw: F)
where
    F: FnOnce(&mut egui::Ui),
{
    let rect = ui.max_rect();
    if ui.rect_contains_pointer(rect) {
        ui.painter().rect_filled(rect, 0.0, hover_wash(dark));
    }
    ui.painter().line_segment(
        [
            egui::pos2(rect.left(), rect.bottom() - 0.5),
            egui::pos2(rect.right(), rect.bottom() - 0.5),
        ],
        egui::Stroke::new(0.5, hairline(dark)),
    );
    draw(ui);
}

/// Right-aligns a short text (numbers) within a table cell, in a monospace
/// face so columns of figures line up.
fn right_aligned(ui: &mut egui::Ui, text: &str) {
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        ui.label(egui::RichText::new(text).monospace());
    });
}

/// One scan pass on a worker thread: scan, persist, read both dirs (local +
/// mirror), aggregate. Mirrors the TUI's refresh semantics: a scan failure
/// keeps the previous aggregate and surfaces in the status line.
fn run_scan_pass(cfg: &Config) -> ScanPayload {
    let rt = match tokio::runtime::Runtime::new() {
        Ok(rt) => rt,
        Err(err) => return Err(format!("tokio 运行时: {err}")),
    };
    let record = match rt.block_on(collect_device_record(cfg)) {
        Ok(record) => record,
        Err(err) => return Err(format!("扫描失败: {err}")),
    };
    let now_text = chrono::Local::now().format("%H:%M:%S").to_string();
    let status = match store::persist(&record, &cfg.data_dir, cfg.netdisk_dir.as_deref()) {
        Ok((_, store::MirrorOutcome::Written)) => format!("已更新 {now_text} · 已镜像"),
        Ok((_, store::MirrorOutcome::Failed(msg))) => format!("已更新 {now_text} · 镜像失败: {msg}"),
        Ok(_) => format!("已更新 {now_text}"),
        Err(err) => format!("扫描成功，写入失败: {err}"),
    };
    let mut dirs: Vec<&std::path::Path> = vec![cfg.data_dir.as_path()];
    if let Some(netdisk) = cfg.netdisk_dir.as_deref() {
        dirs.push(netdisk);
    }
    let records = store::read_device_files_from(&dirs);
    let aggregate = aggregate_records(&records, chrono::Utc::now().timestamp_millis());
    Ok((aggregate, status))
}

fn fleet_period(totals: &FleetPeriods, period: PeriodKey) -> &Period {
    match period {
        PeriodKey::Today => &totals.today,
        PeriodKey::Month => &totals.month,
        PeriodKey::AllTime => &totals.all_time,
    }
}

fn device_period(row: &DeviceRow, period: PeriodKey) -> &Period {
    match period {
        PeriodKey::Today => &row.today,
        PeriodKey::Month => &row.month,
        PeriodKey::AllTime => &row.all_time,
    }
}

/// Table row for the hosts view, formatted for display.
struct HostRow {
    name: String,
    tokens: String,
    cost: String,
    age: String,
    expired: bool,
}

/// Busiest host first; tie-break keeps the order stable between scans.
fn host_rows(agg: &Aggregate, period: PeriodKey, now_ms: i64) -> Vec<HostRow> {
    let mut rows: Vec<&DeviceRow> = agg.devices.iter().collect();
    rows.sort_by(|a, b| {
        device_period(b, period)
            .total_tokens
            .cmp(&device_period(a, period).total_tokens)
            .then_with(|| a.device_id.cmp(&b.device_id))
    });
    rows.into_iter()
        .map(|d| {
            let p = device_period(d, period);
            HostRow {
                name: if d.hostname.is_empty() {
                    d.device_id.clone()
                } else {
                    d.hostname.clone()
                },
                tokens: fmt_tokens(p.total_tokens),
                cost: format!("{:.6}", p.cost_usd),
                age: age_str(&d.updated_at, now_ms),
                expired: d.today_expired,
            }
        })
        .collect()
}

/// Table row for the by-client / by-model views.
struct KeyRow {
    key: String,
    tokens: String,
    cost: Option<String>,
    share: String,
}

fn client_rows(agg: &Aggregate, period: PeriodKey) -> Vec<KeyRow> {
    let period = fleet_period(&agg.totals, period);
    key_rows(&period.clients, None, period.total_tokens)
}

fn model_rows(agg: &Aggregate, period: PeriodKey) -> Vec<KeyRow> {
    let period = fleet_period(&agg.totals, period);
    key_rows(&period.models, Some(&period.model_costs), period.total_tokens)
}

/// Sorted by token count descending, then key ascending.
fn key_rows(
    map: &BTreeMap<String, i64>,
    cost_map: Option<&BTreeMap<String, f64>>,
    total: i64,
) -> Vec<KeyRow> {
    let mut entries: Vec<(&String, &i64)> = map.iter().collect();
    entries.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
    entries
        .into_iter()
        .map(|(key, tokens)| KeyRow {
            key: key.clone(),
            tokens: fmt_tokens(*tokens),
            cost: cost_map.map(|m| format!("{:.6}", m.get(key).copied().unwrap_or(0.0))),
            share: if total > 0 {
                format!("{:.1}%", *tokens as f64 / total as f64 * 100.0)
            } else {
                "-".to_string()
            },
        })
        .collect()
}

/// Loads a system CJK font when available so the Chinese labels render;
/// falls back to egui's default fonts otherwise.
fn install_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    for candidate in [
        "C:/Windows/Fonts/msyh.ttc",
        "C:/Windows/Fonts/simhei.ttf",
        "C:/Windows/Fonts/simsun.ttc",
    ] {
        let Ok(bytes) = std::fs::read(candidate) else {
            continue;
        };
        fonts
            .font_data
            .insert("cjk".to_owned(), egui::FontData::from_owned(bytes).into());
        for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
            fonts
                .families
                .entry(family)
                .or_default()
                .insert(0, "cjk".to_owned());
        }
        break;
    }
    ctx.set_fonts(fonts);
}

/// Opens the egui window and runs until it is closed.
pub fn run(cfg: Config, interval_secs: u64) -> Result<(), String> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1024.0, 700.0])
            .with_min_inner_size([640.0, 400.0])
            .with_title("tokenmon"),
        ..Default::default()
    };
        eframe::run_native(
            "tokenmon",
            options,
            Box::new(move |cc| {
                install_fonts(&cc.egui_ctx);
                let dark = cc
                    .storage
                    .and_then(|s| eframe::get_value::<bool>(s, THEME_KEY))
                    .unwrap_or(true);
                let chart_kind = cc
                    .storage
                    .and_then(|s| eframe::get_value::<ChartKind>(s, CHART_KEY))
                    .unwrap_or(ChartKind::Bars);
                apply_theme(&cc.egui_ctx, dark);
                Ok(Box::new(GuiApp::new(cfg, interval_secs, dark, chart_kind)))
            }),
        )
        .map_err(|err| format!("GUI 启动失败: {err}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::record::{DeviceRecord, PeriodWindows, Window, SCHEMA_VERSION};

    const NOW_MS: i64 = 1_787_652_000_000;
    const TODAY_OPEN: &str = "2026-08-26T00:00:00.000Z";
    const TODAY_CLOSED: &str = "2026-08-25T00:00:00.000Z";

    fn period_with(tokens: i64, cost: f64) -> Period {
        Period {
            total_tokens: tokens,
            cost_usd: cost,
            input: tokens / 2,
            output: tokens / 4,
            cache_read: tokens / 4,
            cache_write: 0,
            clients: BTreeMap::new(),
            models: BTreeMap::new(),
            model_costs: BTreeMap::new(),
        }
    }

    fn record_with(device_id: &str, updated_at: &str, today_ends_at: &str, p: Period) -> DeviceRecord {
        DeviceRecord {
            schema_version: SCHEMA_VERSION,
            device_id: device_id.to_string(),
            hostname: device_id.to_string(),
            platform: "win32-x64".to_string(),
            updated_at: updated_at.to_string(),
            period_windows: PeriodWindows {
                today: Window {
                    key: "2026-08-25".to_string(),
                    ends_at: today_ends_at.to_string(),
                },
                month: Window {
                    key: "2026-08".to_string(),
                    ends_at: "2026-09-01T00:00:00.000Z".to_string(),
                },
            },
            today: p.clone(),
            month: p.clone(),
            all_time: p,
            daily: BTreeMap::new(),
        }
    }

    fn test_app() -> GuiApp {
        let cfg = Config {
            data_dir: std::env::temp_dir(),
            ..Default::default()
        };
        GuiApp::new(cfg, 60, true, ChartKind::Bars)
    }

    #[test]
    fn host_rows_sort_busiest_first_and_format() {
        let a = record_with("host-a", "2026-08-25T09:00:00.000Z", TODAY_OPEN, period_with(100, 1.0));
        let b = record_with("host-b", "2026-08-25T09:00:00.000Z", TODAY_OPEN, period_with(500, 2.5));
        let agg = aggregate_records(&[a, b], NOW_MS);
        let rows = host_rows(&agg, PeriodKey::Today, NOW_MS);
        assert_eq!(rows[0].name, "host-b", "busiest host first");
        assert_eq!(rows[0].tokens, "500");
        assert_eq!(rows[0].cost, "2.500000");
        assert_eq!(rows[1].name, "host-a");
    }

    #[test]
    fn host_rows_mark_expired_host() {
        let fresh = record_with("host-a", "2026-08-25T09:00:00.000Z", TODAY_OPEN, period_with(100, 1.0));
        let stale = record_with("host-b", "2026-08-24T09:00:00.000Z", TODAY_CLOSED, period_with(200, 2.0));
        let agg = aggregate_records(&[fresh, stale], NOW_MS);
        let rows = host_rows(&agg, PeriodKey::Today, NOW_MS);
        assert!(rows.iter().find(|r| r.name == "host-b").unwrap().expired);
        assert!(!rows.iter().find(|r| r.name == "host-a").unwrap().expired);
        assert_eq!(rows.iter().find(|r| r.name == "host-b").unwrap().age, "1d ago");
    }

    #[test]
    fn model_rows_carry_cost_column() {
        let mut p = period_with(400, 1.24);
        p.models.insert("deepseek-x".to_string(), 400);
        p.model_costs.insert("deepseek-x".to_string(), 1.24);
        let rec = record_with("host-a", "2026-08-25T09:00:00.000Z", TODAY_OPEN, p);
        let agg = aggregate_records(&[rec], NOW_MS);
        let rows = model_rows(&agg, PeriodKey::Today);
        assert_eq!(rows[0].key, "deepseek-x");
        assert_eq!(rows[0].tokens, "400");
        assert_eq!(rows[0].cost.as_deref(), Some("1.240000"));
        assert_eq!(rows[0].share, "100.0%");
    }

    #[test]
    fn client_rows_have_no_cost_column() {
        let mut p = period_with(100, 1.0);
        p.clients.insert("codex".to_string(), 100);
        let rec = record_with("host-a", "2026-08-25T09:00:00.000Z", TODAY_OPEN, p);
        let agg = aggregate_records(&[rec], NOW_MS);
        let rows = client_rows(&agg, PeriodKey::Today);
        assert_eq!(rows[0].key, "codex");
        assert_eq!(rows[0].cost, None, "clients carry no per-client cost");
    }

    #[test]
    fn keys_share_handles_zero_total() {
        let rows = key_rows(&BTreeMap::new(), None, 0);
        assert!(rows.is_empty());
    }

    #[test]
    fn apply_scan_result_ok_updates_aggregate_and_status() {
        let mut app = test_app();
        let rec = record_with("host-a", "2026-08-25T09:00:00.000Z", TODAY_OPEN, period_with(100, 1.0));
        let agg = aggregate_records(&[rec], NOW_MS);
        app.apply_scan_result(Ok((agg.clone(), "已更新 12:00:00".to_string())));
        assert!(!app.scanning);
        assert!(!app.status_is_error);
        assert_eq!(app.status, "已更新 12:00:00");
        let shown = app.aggregate.as_ref().expect("aggregate stored");
        assert_eq!(shown.totals.today.total_tokens, 100);
    }

    #[test]
    fn apply_scan_result_failure_keeps_previous_data_and_marks_error() {
        let mut app = test_app();
        let rec = record_with("host-a", "2026-08-25T09:00:00.000Z", TODAY_OPEN, period_with(100, 1.0));
        let agg = aggregate_records(&[rec], NOW_MS);
        app.apply_scan_result(Ok((agg, "已更新 12:00:00".to_string())));
        app.apply_scan_result(Err("扫描失败: tokscale exploded".to_string()));
        assert!(!app.scanning);
        assert!(app.status_is_error);
        assert_eq!(app.status, "扫描失败: tokscale exploded");
        let shown = app.aggregate.as_ref().expect("previous data kept");
        assert_eq!(shown.totals.today.total_tokens, 100);
    }
}