//! Slint GUI: fleet viewer with a background scan thread (results delivered
//! via `slint::invoke_from_event_loop` — the official threading rule: worker
//! threads never touch component handles). Data pipeline is the shared
//! `fleet::scan_pass`; chart geometry is precomputed in Rust from the same
//! `chart::TrendData` the egui frontend uses.

use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use slint::{ComponentHandle, ModelRc, VecModel, Weak};

use crate::aggregate::{Aggregate, DeviceRow};
use crate::chart::{self, ChartKind};
use crate::config::Config;
use crate::fleet;
use crate::format::{age_str, fmt_tokens};
use crate::record::Period;

use chrono::Datelike;

slint::include_modules!();

/// Preferences persist between runs at `%APPDATA%\tokenmon\gui-state.json`
/// (missing file tolerated). Separate from eframe's storage on purpose: the
/// two frontends must not fight over one settings file.
fn state_file() -> std::path::PathBuf {
    std::env::var_os("APPDATA")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("tokenmon")
        .join("gui-state.json")
}

#[derive(Debug, Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
struct GuiState {
    dark: Option<bool>,
    chartkind: Option<u8>, // 0 bars, 1 line, 2 heatmap, 3 skyline
}

impl GuiState {
    fn load() -> GuiState {
        std::fs::read_to_string(state_file())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    fn save(&self) {
        let file = state_file();
        if let Some(dir) = file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(json) = serde_json::to_string(self) {
            let _ = std::fs::write(file, json);
        }
    }
}

fn kind_from_index(i: i32) -> ChartKind {
    match i {
        0 => ChartKind::Bars,
        1 => ChartKind::Line,
        2 => ChartKind::Heatmap,
        _ => ChartKind::Skyline,
    }
}

fn index_from_kind(k: ChartKind) -> i32 {
    match k {
        ChartKind::Bars => 0,
        ChartKind::Line => 1,
        ChartKind::Heatmap => 2,
        ChartKind::Skyline => 3,
    }
}

/// UI-thread state shared between the 1s timer, the callbacks, and the scan
/// delivery closure. Everything except `weak` is an Arc so the worker thread
/// can hand its result back through the event loop.
struct App {
    cfg: Config,
    interval: Duration,
    weak: Weak<MainWindow>,
    cache: Arc<Mutex<Option<Aggregate>>>,
    scanning: Arc<AtomicBool>,
    next_scan_at: Arc<Mutex<Instant>>,
    state: Arc<Mutex<GuiState>>,
}

impl App {
    /// Spawns one background scan; ignored while a scan is already running.
    fn start_scan(&self) {
        if self.scanning.swap(true, Ordering::SeqCst) {
            return;
        }
        if let Some(w) = self.weak.upgrade() {
            w.set_scanning(true);
            w.set_statustext("扫描中…".into());
            w.set_statuserror(false);
        }
        let cfg = self.cfg.clone();
        let interval = self.interval;
        let weak = self.weak.clone();
        let cache = self.cache.clone();
        let scanning = self.scanning.clone();
        let next_at = self.next_scan_at.clone();
        std::thread::spawn(move || {
            let payload: fleet::ScanPayload = fleet::scan_pass(&cfg);
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(w) = weak.upgrade() {
                    match payload {
                        Ok((agg, status)) => {
                            w.set_statustext(status.into());
                            w.set_statuserror(false);
                            w.set_hasdata(true);
                            apply_aggregate(&w, &agg);
                            *cache.lock().unwrap() = Some(agg);
                        }
                        Err(err) => {
                            w.set_statustext(err.into());
                            w.set_statuserror(true);
                        }
                    }
                    w.set_scanning(false);
                }
                *next_at.lock().unwrap() = Instant::now() + interval;
                scanning.store(false, Ordering::SeqCst);
            });
        });
    }
}

/// Opens the Slint window and runs until it is closed.
pub fn run(cfg: Config, interval_secs: u64) -> Result<(), String> {
    let state = GuiState::load();
    let window = MainWindow::new()
        .map_err(|err| format!("could not open the Slint window: {err}"))?;

    window.set_dark_via_state(state.dark.unwrap_or(true));
    window.set_chartkind(index_from_kind(match state.chartkind {
        Some(1) => ChartKind::Line,
        Some(2) => ChartKind::Heatmap,
        Some(3) => ChartKind::Skyline,
        _ => ChartKind::Bars,
    }));
    window.set_metatext(
        format!(
            "{} · host={} · platform={}",
            crate::record::device_id_from_hostname(&cfg.hostname),
            cfg.hostname,
            cfg.platform
        )
        .into(),
    );
    window.set_statustext("初始化…".into());
    window.set_nextscanin(0);
    window.set_hasdata(false);

    let app = Rc::new(App {
        interval: Duration::from_secs(interval_secs.max(1)),
        weak: window.as_weak(),
        cache: Arc::new(Mutex::new(None)),
        scanning: Arc::new(AtomicBool::new(false)),
        next_scan_at: Arc::new(Mutex::new(Instant::now())),
        state: Arc::new(Mutex::new(state)),
        cfg,
    });

    // ── callbacks from the UI ──
    {
        let app = app.clone();
        window.on_scannow(move || app.start_scan());
    }
    {
        let app = app.clone();
        let weak = window.as_weak();
        window.on_toggletheme(move || {
            let dark = weak.upgrade().map(|w| w.global::<Theme>().get_dark()).unwrap_or(true);
            let mut st = app.state.lock().unwrap();
            st.dark = Some(dark);
            st.save();
        });
    }
    {
        let app = app.clone();
        let weak = window.as_weak();
        window.on_chartkindchanged(move |kind_index| {
            let kind = kind_from_index(kind_index);
            {
                let mut st = app.state.lock().unwrap();
                st.chartkind = Some(kind_index as u8);
                st.save();
            }
            if let Some(w) = weak.upgrade() {
                w.set_chartkind(kind_index);
                let cache = app.cache.lock().unwrap().clone();
                if let Some(agg) = cache {
                    rebuild_chart(&w, &agg, kind);
                }
            }
        });
    }
    {
        // Scope/view switches only filter the local cache; no rescan.
        let app = app.clone();
        let weak = window.as_weak();
        window.on_tablefilterchanged(move || {
            if let Some(w) = weak.upgrade() {
                let (view, scope) = (w.get_view(), w.get_scope());
                let cache = app.cache.lock().unwrap().clone();
                if let Some(agg) = cache {
                    rebuild_tables(&w, &agg, view, scope);
                }
            }
        });
    }

    // ── 1s timer: countdown refresh + due-scan trigger (kept alive locally) ──
    let scan_timer = slint::Timer::default();
    {
        let app = app.clone();
        scan_timer.start(slint::TimerMode::Repeated, Duration::from_secs(1), move || {
            let now = Instant::now();
            let due = *app.next_scan_at.lock().unwrap();
            let remaining = due.saturating_duration_since(now).as_secs();
            if let Some(w) = app.weak.upgrade() {
                w.set_nextscanin(remaining as i32);
            }
            if now >= due {
                app.start_scan();
            }
        });
    }

    // First scan right away.
    app.start_scan();

    window.run().map_err(|err| format!("Slint window error: {err}"))?;
    Ok(())
}

impl MainWindow {
    /// `Theme.dark` lives on the exported global; this wrapper keeps the
    /// startup wiring readable.
    fn set_dark_via_state(&self, dark: bool) {
        self.global::<Theme>().set_dark(dark);
    }
}

/// Rebuilds every bound model from one aggregate. UI thread only.
fn apply_aggregate(w: &MainWindow, agg: &Aggregate) {
    let t = &agg.totals;
    w.set_kpitodaytokens(fmt_tokens(t.today.total_tokens).into());
    w.set_kpitodaycost(format!("${:.2}", t.today.cost_usd).into());
    w.set_kpimonthtokens(fmt_tokens(t.month.total_tokens).into());
    w.set_kpimonthcost(format!("${:.2}", t.month.cost_usd).into());
    w.set_kpialltokens(fmt_tokens(t.all_time.total_tokens).into());
    w.set_kpiallcost(format!("${:.2}", t.all_time.cost_usd).into());
    rebuild_tables(w, agg, w.get_view(), w.get_scope());
    rebuild_chart(w, agg, kind_from_index(w.get_chartkind()));
}

fn rebuild_tables(w: &MainWindow, agg: &Aggregate, view: i32, scope: i32) {
    let now_ms = chrono::Utc::now().timestamp_millis();
    fn period_of<'a>(d: &'a DeviceRow, scope: i32) -> &'a Period {
        match scope {
            0 => &d.today,
            1 => &d.month,
            _ => &d.all_time,
        }
    }
    if view == 0 {
        // Hosts: busiest first, stable tie-break (mirrors the egui table).
        let mut rows: Vec<&DeviceRow> = agg.devices.iter().collect();
        rows.sort_by(|a, b| {
            period_of(b, scope)
                .total_tokens
                .cmp(&period_of(a, scope).total_tokens)
                .then_with(|| a.device_id.cmp(&b.device_id))
        });
        let model: Vec<HostRow> = rows
            .iter()
            .map(|d| {
                let p = period_of(d, scope);
                HostRow {
                    name: if d.hostname.is_empty() {
                        d.device_id.clone()
                    } else {
                        d.hostname.clone()
                    }
                    .into(),
                    tokens: fmt_tokens(p.total_tokens).into(),
                    cost: format!("{:.6}", p.cost_usd).into(),
                    age: age_str(&d.updated_at, now_ms).into(),
                    expired: d.today_expired,
                }
            })
            .collect();
        w.set_hostsmodel(ModelRc::from(Rc::new(VecModel::from(model))));
    } else {
        // Clients (no cost) / models (cost + share).
        let fleet = match scope {
            0 => &agg.totals.today,
            1 => &agg.totals.month,
            _ => &agg.totals.all_time,
        };
        let total = fleet.total_tokens;
        let (map, cost_map) = if view == 1 {
            (&fleet.clients, None)
        } else {
            (&fleet.models, Some(&fleet.model_costs))
        };
        let mut entries: Vec<(&String, &i64)> = map.iter().collect();
        entries.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
        let model: Vec<KeyRow> = entries
            .iter()
            .map(|(key, tokens)| KeyRow {
                key: (*key).clone().into(),
                tokens: fmt_tokens(**tokens).into(),
                cost: cost_map
                    .map(|m| format!("{:.6}", m.get(*key).copied().unwrap_or(0.0)))
                    .unwrap_or_default()
                    .into(),
                share: if total > 0 {
                    format!("{:.1}%", **tokens as f64 / total as f64 * 100.0)
                } else {
                    "-".to_string()
                }
                .into(),
            })
            .collect();
        w.set_keysmodel(ModelRc::from(Rc::new(VecModel::from(model))));
    }
}

/// Chart geometry: bars/cells/towers precomputed in Rust; the .slint layer
/// positions everything proportionally so window resizing needs no recompute.
fn rebuild_chart(w: &MainWindow, agg: &Aggregate, kind: ChartKind) {
    let today = chrono::Local::now().date_naive();
    let data = chart::TrendData::collect(&agg.fleet_daily, kind.window_days(), today);
    let empty_bars: ModelRc<BarElem> = ModelRc::from(Rc::new(VecModel::from(Vec::new())));
    let empty_cells: ModelRc<CellElem> = ModelRc::from(Rc::new(VecModel::from(Vec::new())));
    let empty_towers: ModelRc<TowerElem> = ModelRc::from(Rc::new(VecModel::from(Vec::new())));
    if data.is_empty_data() {
        w.set_chartempty(true);
        w.set_barsmodel(empty_bars);
        w.set_cellsmodel(empty_cells);
        w.set_towersmodel(empty_towers);
        return;
    }
    w.set_chartempty(false);
    match kind {
        ChartKind::Bars | ChartKind::Line => {
            let n = data.slots.len();
            let peak = data.peak.max(1) as f32;
            let peak_idx = data
                .slots
                .iter()
                .enumerate()
                .max_by_key(|(_, (_, d))| d.tokens)
                .map(|(i, _)| i);
            let mut elems: Vec<BarElem> = Vec::with_capacity(n);
            let mut path = String::new();
            for (i, (date, day)) in data.slots.iter().enumerate() {
                let frac = if day.tokens > 0 {
                    (day.tokens as f32 / peak).max(0.01)
                } else {
                    0.0
                };
                let slot = if kind == ChartKind::Line && n > 1 {
                    i as f32 / (n - 1) as f32
                } else {
                    (i as f32 + 0.5) / n as f32
                };
                elems.push(BarElem {
                    slot,
                    fraction: frac,
                    date: date.format("%Y-%m-%d").to_string().into(),
                    label: if i == 0 || i == n - 1 {
                        date.format("%m-%d").to_string().into()
                    } else {
                        "".into()
                    },
                    tokens: fmt_tokens(day.tokens).into(),
                    cost: format!("${:.2}", day.cost).into(),
                    peak: Some(i) == peak_idx && day.tokens > 0,
                });
                if kind == ChartKind::Line {
                    // Virtual 1000×100 space; y=100 is the baseline.
                    let x = if n > 1 { i as f32 / (n - 1) as f32 * 1000.0 } else { 0.0 };
                    let y = 100.0 - frac * 100.0;
                    path.push_str(&if i == 0 {
                        format!("M {x:.1} {y:.1}")
                    } else {
                        format!(" L {x:.1} {y:.1}")
                    });
                }
            }
            w.set_barsmodel(ModelRc::from(Rc::new(VecModel::from(elems))));
            if kind == ChartKind::Line {
                w.set_linepath(path.into());
            }
            w.set_cellsmodel(empty_cells);
            w.set_towersmodel(empty_towers);
        }
        ChartKind::Heatmap | ChartKind::Skyline => {
            let (cells, weeks) = chart::build_grid(&data);
            let peak = data.peak.max(1);
            w.set_gridcols(weeks as i32);
            let mut last_month = None;
            let cellems: Vec<CellElem> = cells
                .iter()
                .map(|c| {
                    // Month tag on the first Sunday-headed column of each month
                    // (mirrors the egui heatmap labels).
                    let month = if c.row == 0 && last_month != Some(c.date.month()) {
                        last_month = Some(c.date.month());
                        format!("{}月", c.date.month())
                    } else {
                        String::new()
                    };
                    CellElem {
                        x: c.col as f32,
                        y: c.row as f32,
                        level: chart::heat_level(c.day.tokens, peak) as i32,
                        month: month.into(),
                        date: c.date.format("%Y-%m-%d").to_string().into(),
                        tokens: fmt_tokens(c.day.tokens).into(),
                        cost: format!("${:.2}", c.day.cost).into(),
                    }
                })
                .collect();
            w.set_cellsmodel(ModelRc::from(Rc::new(VecModel::from(cellems))));
            w.set_barsmodel(empty_bars);
            if kind == ChartKind::Skyline {
                // Virtual isometric space (egui formula, tw=10/th=5.5/max_h=96).
                let tw = 10.0f32;
                let th = 5.5f32;
                let hw = tw * 0.5;
                let hh = th * 0.5;
                let max_h = 96.0f32;
                let origin_x = 12.0 + 7.0 * hw;
                let origin_y = 22.0 + max_h;
                let vb_w = origin_x + weeks as f32 * hw + 12.0;
                let vb_h = origin_y + (weeks as f32 + 7.0) * hh + 34.0;
                // Painter's algorithm: farthest layers first (col+row ascending).
                let mut ordered: Vec<&chart::GridCell> = cells.iter().collect();
                ordered.sort_by_key(|c| c.col + c.row);
                let towers: Vec<TowerElem> = ordered
                    .iter()
                    .map(|c| {
                        let day = &c.day;
                        let h = if day.tokens > 0 {
                            1.5 + day.tokens as f32 / peak as f32 * max_h
                        } else {
                            1.2
                        };
                        let cx = origin_x + (c.col as f32 - c.row as f32) * hw;
                        let gy = origin_y + (c.col as f32 + c.row as f32) * hh;
                        let yc = gy - h;
                        let f = |v: f32| format!("{v:.1}");
                        TowerElem {
                            top: format!(
                                "M {} {} L {} {} L {} {} L {} {} Z",
                                f(cx),
                                f(yc - hh),
                                f(cx + hw),
                                f(yc),
                                f(cx),
                                f(yc + hh),
                                f(cx - hw),
                                f(yc)
                            )
                            .into(),
                            left: format!(
                                "M {} {} L {} {} L {} {} L {} {} Z",
                                f(cx - hw),
                                f(yc),
                                f(cx),
                                f(yc + hh),
                                f(cx),
                                f(yc + hh + h),
                                f(cx - hw),
                                f(yc + h)
                            )
                            .into(),
                            right: format!(
                                "M {} {} L {} {} L {} {} L {} {} Z",
                                f(cx),
                                f(yc + hh),
                                f(cx + hw),
                                f(yc),
                                f(cx + hw),
                                f(yc + h),
                                f(cx),
                                f(yc + hh + h)
                            )
                            .into(),
                            bx: cx - hw - 1.0,
                            by: yc - hh - 1.0,
                            bw: 2.0 * hw + 2.0,
                            bh: hh * 2.0 + h + 2.0,
                            level: chart::heat_level(day.tokens, peak) as i32,
                            ground: day.tokens <= 0,
                            date: c.date.format("%Y-%m-%d").to_string().into(),
                            tokens: fmt_tokens(day.tokens).into(),
                            cost: format!("${:.2}", day.cost).into(),
                        }
                    })
                    .collect();
                w.set_skyvbw(vb_w);
                w.set_skyvbh(vb_h);
                w.set_towersmodel(ModelRc::from(Rc::new(VecModel::from(towers))));
            } else {
                w.set_towersmodel(empty_towers);
            }
        }
    }
}