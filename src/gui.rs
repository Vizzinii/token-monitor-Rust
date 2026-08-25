//! egui desktop GUI: fleet viewer with a background scan thread, so a slow
//! tokscale scan never freezes the window. Reuses the whole data pipeline
//! (scan → persist → aggregate) that the TUI drives on its event loop.

use std::collections::BTreeMap;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use eframe::egui;
use egui_extras::{Column, TableBuilder};

use crate::aggregate::{aggregate_records, Aggregate, DeviceRow, FleetPeriods};
use crate::config::Config;
use crate::format::{age_str, fmt_tokens};
use crate::record::Period;
use crate::scan::collect_device_record;
use crate::store;

/// One finished scan pass: the aggregate to render plus a status line, or
/// the failure text (the previous aggregate stays on screen).
type ScanPayload = Result<(Aggregate, String), String>;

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
    tx: Sender<ScanMsg>,
    rx: Receiver<ScanMsg>,
}

impl GuiApp {
    fn new(cfg: Config, interval_secs: u64) -> Self {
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
        self.draw_ui(ui);
    }
}

impl GuiApp {
    fn draw_ui(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(format!(
                "{} host={} platform={}",
                crate::record::device_id_from_hostname(&self.cfg.hostname),
                self.cfg.hostname,
                self.cfg.platform
            ));
        });
        match &self.aggregate {
            Some(agg) => {
                let t = &agg.totals;
                ui.horizontal(|ui| {
                    ui.strong(format!(
                        "fleet tokens  今天 {} · 本月 {} · 全部 {}",
                        fmt_tokens(t.today.total_tokens),
                        fmt_tokens(t.month.total_tokens),
                        fmt_tokens(t.all_time.total_tokens),
                    ));
                });
                ui.horizontal(|ui| {
                    ui.strong(format!(
                        "fleet cost  今天 ${:.6} · 本月 ${:.6} · 全部 ${:.6}",
                        t.today.cost_usd, t.month.cost_usd, t.all_time.cost_usd,
                    ));
                });
            }
            None => {
                ui.label("首次扫描进行中…");
            }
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
            ui.separator();
            if self.scanning {
                ui.spinner();
                ui.label("扫描中…");
            } else if ui.button("立即扫描").clicked() {
                self.start_scan();
            }
        });
        ui.add_space(4.0);
        match &self.aggregate {
            Some(agg) => match self.view {
                View::Hosts => self.hosts_table(ui, agg),
                View::Clients => self.keys_table(ui, agg, false),
                View::Models => self.keys_table(ui, agg, true),
            },
            None => {
                ui.label("未找到设备记录 — 等待首次扫描完成，或先运行 `tokenmon collect --once`");
            }
        }
        ui.separator();
        ui.horizontal(|ui| {
            if self.status_is_error {
                ui.colored_label(egui::Color32::LIGHT_RED, &self.status);
            } else {
                ui.label(&self.status);
            }
            let countdown = self
                .next_scan_at
                .saturating_duration_since(Instant::now())
                .as_secs();
            ui.label(format!("下次扫描 {countdown}s"));
        });
    }

    fn hosts_table(&self, ui: &mut egui::Ui, agg: &Aggregate) {
        let now_ms = chrono::Utc::now().timestamp_millis();
        let rows = host_rows(agg, self.period, now_ms);
        TableBuilder::new(ui)
            .striped(true)
            .column(Column::initial(180.0).at_least(120.0))
            .column(Column::initial(110.0).at_least(80.0))
            .column(Column::initial(100.0).at_least(80.0))
            .column(Column::initial(90.0).at_least(70.0))
            .header(22.0, |mut header| {
                header.col(|ui| {
                    ui.strong("主机");
                });
                header.col(|ui| {
                    ui.strong("tokens");
                });
                header.col(|ui| {
                    ui.strong("costUsd");
                });
                header.col(|ui| {
                    ui.strong("更新于");
                });
            })
            .body(|mut body| {
                for row in &rows {
                    body.row(20.0, |mut r| {
                        r.col(|ui| {
                            if row.expired {
                                ui.weak(&row.name);
                            } else {
                                ui.label(&row.name);
                            }
                        });
                        r.col(|ui| {
                            ui.label(&row.tokens);
                        });
                        r.col(|ui| {
                            ui.label(&row.cost);
                        });
                        r.col(|ui| {
                            ui.label(&row.age);
                        });
                    });
                }
            });
    }

    fn keys_table(&self, ui: &mut egui::Ui, agg: &Aggregate, with_cost: bool) {
        let rows = if self.view == View::Clients {
            client_rows(agg, self.period)
        } else {
            model_rows(agg, self.period)
        };
        let title = if self.view == View::Clients { "客户端" } else { "模型" };
        TableBuilder::new(ui)
            .striped(true)
            .column(Column::initial(220.0).at_least(140.0))
            .column(Column::initial(100.0).at_least(70.0))
            .column(Column::initial(90.0).at_least(60.0))
            .column(Column::initial(80.0).at_least(60.0))
            .header(22.0, |mut header| {
                header.col(|ui| {
                    ui.strong(title);
                });
                header.col(|ui| {
                    ui.strong("tokens");
                });
                if with_cost {
                    header.col(|ui| {
                        ui.strong("cost");
                    });
                }
                header.col(|ui| {
                    ui.strong("占比");
                });
            })
            .body(|mut body| {
                for row in &rows {
                    body.row(20.0, |mut r| {
                        r.col(|ui| {
                            ui.label(&row.key);
                        });
                        r.col(|ui| {
                            ui.label(&row.tokens);
                        });
                        if let Some(cost) = &row.cost {
                            r.col(|ui| {
                                ui.label(cost);
                            });
                        }
                        r.col(|ui| {
                            ui.label(&row.share);
                        });
                    });
                }
            });
    }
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
            .with_inner_size([960.0, 640.0])
            .with_min_inner_size([640.0, 400.0])
            .with_title("tokenmon"),
        ..Default::default()
    };
    eframe::run_native(
        "tokenmon",
        options,
        Box::new(move |cc| {
            install_fonts(&cc.egui_ctx);
            Ok(Box::new(GuiApp::new(cfg, interval_secs)))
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
        }
    }

    fn test_app() -> GuiApp {
        let cfg = Config {
            data_dir: std::env::temp_dir(),
            ..Default::default()
        };
        GuiApp::new(cfg, 60)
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