//! Tauri command surface: the web frontend polls `refresh_dashboard` and the
//! Rust side does everything else (scan → persist → aggregate → trend). DTOs
//! keep the wire format stable independently of the data-layer structs.
//!
//! Design tokens and SVG geometry follow token-monitor (github.com/Javis603/
//! token-monitor, MIT) — see ui-web/ file headers for attribution.

use chrono::Datelike;
use tokenmon::aggregate::{Aggregate, DeviceRow};
use tokenmon::chart::TrendData;
use tokenmon::config;
use tokenmon::fleet;
use tokenmon::store::MirrorOutcome;

use std::sync::{Arc, Mutex};

/// Cached result of the last full scan pass: `day_detail` filters one day out
/// of it in memory instead of rescanning, and `refresh_dashboard` refreshes
/// it. `Arc` so the blocking worker can own it across the `.await`.
#[derive(Clone, Default)]
struct AppState(Arc<Mutex<Option<Aggregate>>>);

#[derive(Debug, serde::Serialize)]
struct KpiView {
    tokens: i64,
    cost: f64,
}

/// Main status level: an exclusive enum (review-frontend.md 原则 4), never two
/// booleans whose winner the CSS cascade decides. `warn` has no producer yet;
/// it exists so frontends can rely on the shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
#[allow(dead_code)]
enum StatusLevel {
    Ok,
    Warn,
    Error,
}

/// Mirror state as its own dimension. `NotConfigured` must not masquerade as
/// success or failure, so it travels as an enum, not a bool.
#[derive(Debug, serde::Serialize)]
struct MirrorView {
    /// "ok" (written, or fresh-throttled) | "failed" | "off" (not configured)
    state: String,
    message: Option<String>,
}

#[derive(Debug, serde::Serialize)]
struct StatusView {
    level: StatusLevel,
    text: String,
    mirror: MirrorView,
}

impl From<&fleet::PassStatus> for StatusView {
    fn from(pass: &fleet::PassStatus) -> Self {
        let mirror = match &pass.mirror {
            MirrorOutcome::Written | MirrorOutcome::Unchanged => MirrorView {
                state: "ok".into(),
                message: None,
            },
            MirrorOutcome::Failed(msg) => MirrorView {
                state: "failed".into(),
                message: Some(msg.clone()),
            },
            MirrorOutcome::NotConfigured => MirrorView {
                state: "off".into(),
                message: None,
            },
        };
        StatusView {
            level: if pass.store_ok {
                StatusLevel::Ok
            } else {
                StatusLevel::Error
            },
            text: pass.text.clone(),
            mirror,
        }
    }
}

#[derive(Debug, serde::Serialize)]
struct DayView {
    date: String,
    tokens: i64,
    cost: f64,
}

#[derive(Debug, serde::Serialize)]
struct DeviceView {
    hostname: String,
    updated_at: String,
    expired: bool,
    today_tokens: i64,
    today_cost: f64,
    month_tokens: i64,
    month_cost: f64,
}

#[derive(Debug, serde::Serialize)]
struct ModelView {
    model: String,
    tokens: i64,
    cost: f64,
}

#[derive(Debug, serde::Serialize)]
struct ModelsView {
    today: Vec<ModelView>,
    month: Vec<ModelView>,
    all_time: Vec<ModelView>,
}

/// Per-client usage. The store only tracks client→tokens (no per-client cost
/// exists anywhere in Rust — pricing is per-model), so this view has no cost
/// field by design, matching the egui/TUI client views.
#[derive(Debug, serde::Serialize)]
struct ClientView {
    name: String,
    tokens: i64,
}

#[derive(Debug, serde::Serialize)]
struct ClientsView {
    today: Vec<ClientView>,
    month: Vec<ClientView>,
    all_time: Vec<ClientView>,
}

/// One local calendar day's by-model and by-client rows, served from the
/// cached aggregate's v4 per-day breakdown without a rescan.
#[derive(Debug, serde::Serialize)]
struct DayDetailView {
    date: String,
    models: Vec<ModelView>,
    clients: Vec<ClientView>,
}

#[derive(Debug, serde::Serialize)]
struct DashboardView {
    today: KpiView,
    month: KpiView,
    all_time: KpiView,
    status: StatusView,
    daily30: Vec<DayView>,
    daily366: Vec<DayView>,
    devices: Vec<DeviceView>,
    models: ModelsView,
    clients: ClientsView,
    /// Earliest local day with a per-day breakdown (v4 records); the date
    /// picker's `min`. `None` when no record has a breakdown yet.
    detail_first_date: Option<String>,
}

fn kpi_view(period: &tokenmon::record::Period) -> KpiView {
    KpiView {
        tokens: period.total_tokens,
        cost: period.cost_usd,
    }
}

fn day_views(series: &TrendData) -> Vec<DayView> {
    series
        .slots
        .iter()
        .map(|(date, total)| DayView {
            date: format!(
                "{:04}-{:02}-{:02}",
                date.year(),
                date.month(),
                date.day()
            ),
            tokens: total.tokens,
            cost: total.cost,
        })
        .collect()
}

fn device_views(devices: &[DeviceRow]) -> Vec<DeviceView> {
    devices
        .iter()
    .map(|row| DeviceView {
        hostname: row.hostname.clone(),
            updated_at: row.updated_at.clone(),
            expired: row.today_expired && row.month_expired,
            today_tokens: row.today.total_tokens,
            today_cost: row.today.cost_usd,
            month_tokens: row.month.total_tokens,
            month_cost: row.month.cost_usd,
        })
        .collect()
}

fn model_views(period: &tokenmon::record::Period) -> Vec<ModelView> {
    let mut rows: Vec<ModelView> = period
        .models
        .iter()
        .map(|(model, tokens)| ModelView {
            model: model.clone(),
            tokens: *tokens,
            cost: period.model_costs.get(model).copied().unwrap_or(0.0),
        })
        .collect();
    rows.sort_by(|a, b| b.tokens.cmp(&a.tokens));
    rows
}

fn models_view(aggregate: &Aggregate) -> ModelsView {
    ModelsView {
        today: model_views(&aggregate.totals.today),
        month: model_views(&aggregate.totals.month),
        all_time: model_views(&aggregate.totals.all_time),
    }
}

fn client_views(period: &tokenmon::record::Period) -> Vec<ClientView> {
    let mut rows: Vec<ClientView> = period
        .clients
        .iter()
        .map(|(name, tokens)| ClientView {
            name: name.clone(),
            tokens: *tokens,
        })
        .collect();
    rows.sort_by(|a, b| b.tokens.cmp(&a.tokens));
    rows
}

fn clients_view(aggregate: &Aggregate) -> ClientsView {
    ClientsView {
        today: client_views(&aggregate.totals.today),
        month: client_views(&aggregate.totals.month),
        all_time: client_views(&aggregate.totals.all_time),
    }
}

fn day_models(day: &tokenmon::record::DayTotal) -> Vec<ModelView> {
    let mut rows: Vec<ModelView> = day
        .models
        .iter()
        .map(|(model, tokens)| ModelView {
            model: model.clone(),
            tokens: *tokens,
            cost: day.model_costs.get(model).copied().unwrap_or(0.0),
        })
        .collect();
    rows.sort_by(|a, b| b.tokens.cmp(&a.tokens));
    rows
}

fn day_clients(day: &tokenmon::record::DayTotal) -> Vec<ClientView> {
    let mut rows: Vec<ClientView> = day
        .clients
        .iter()
        .map(|(name, tokens)| ClientView {
            name: name.clone(),
            tokens: *tokens,
        })
        .collect();
    rows.sort_by(|a, b| b.tokens.cmp(&a.tokens));
    rows
}

fn day_detail_view(aggregate: &Aggregate, date: &str) -> DayDetailView {
    let empty = tokenmon::record::DayTotal::default();
    let day = aggregate.fleet_daily.get(date).unwrap_or(&empty);
    DayDetailView {
        date: date.to_string(),
        models: day_models(day),
        clients: day_clients(day),
    }
}

/// Full dashboard payload after one fresh scan pass. The frontend polls this
/// every 60 s and on the manual refresh button; the status line mirrors the
/// TUI/egui wording so behavior stays identical across frontends.
///
/// Async + spawn_blocking: a scan pass parses every client log (seconds of
/// work). Tauri runs sync commands inline on the WebView2 main thread, which
/// froze the UI for the whole scan; blocking work must go to a worker thread.
/// The aggregate also lands in `AppState` so `day_detail` can serve a picked
/// day from memory.
#[tauri::command]
async fn refresh_dashboard(state: tauri::State<'_, AppState>) -> Result<DashboardView, String> {
    let cache = state.0.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let (aggregate, view) = build_dashboard()?;
        if let Ok(mut cached) = cache.lock() {
            *cached = Some(aggregate);
        }
        Ok(view)
    })
    .await
    .map_err(|err| format!("扫描线程: {err}"))?
}

/// By-model and by-client rows for one local calendar day. Served from the
/// aggregate cached by the last `refresh_dashboard`; a scan pass only runs
/// when the cache is still cold (e.g. a pick before the first refresh lands).
#[tauri::command]
async fn day_detail(state: tauri::State<'_, AppState>, date: String) -> Result<DayDetailView, String> {
    chrono::NaiveDate::parse_from_str(&date, "%Y-%m-%d").map_err(|_| format!("无效日期 {date}"))?;
    let cache = state.0.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let cached = cache
            .lock()
            .map_err(|err| format!("状态锁: {err}"))?
            .clone();
        let aggregate = match cached {
            Some(aggregate) => aggregate,
            None => {
                let (aggregate, _) = build_dashboard()?;
                if let Ok(mut slot) = cache.lock() {
                    *slot = Some(aggregate.clone());
                }
                aggregate
            }
        };
        Ok(day_detail_view(&aggregate, &date))
    })
    .await
    .map_err(|err| format!("扫描线程: {err}"))?
}

fn build_dashboard() -> Result<(Aggregate, DashboardView), String> {
    let cfg = config::load(None, None);
    let (aggregate, pass) = fleet::scan_pass(&cfg)?;
    let today = chrono::Local::now().date_naive();
    let daily30 = day_views(&TrendData::collect(&aggregate.fleet_daily, 30, today));
    let daily366 = day_views(&TrendData::collect(&aggregate.fleet_daily, 366, today));
    let detail_first_date = aggregate.fleet_daily.keys().next().cloned();
    let view = DashboardView {
        today: kpi_view(&aggregate.totals.today),
        month: kpi_view(&aggregate.totals.month),
        all_time: kpi_view(&aggregate.totals.all_time),
        status: StatusView::from(&pass),
        daily30,
        daily366,
        devices: device_views(&aggregate.devices),
        models: models_view(&aggregate),
        clients: clients_view(&aggregate),
        detail_first_date,
    };
    Ok((aggregate, view))
}

fn build_app() -> tauri::Builder<tauri::Wry> {
    tauri::Builder::<tauri::Wry>::default()
        // Must be the first-registered plugin (upstream docs): a second exe
        // launch detects the running instance and exits itself, then this
        // callback in the *first* instance raises its window instead.
        .plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
            use tauri::Manager;
            if let Some(win) = app.get_webview_window("main") {
                let _ = win.show();
                let _ = win.unminimize();
                let _ = win.set_focus();
            }
        }))
        .manage(AppState::default())
        .setup(|app| {
            // Acrylic (Windows 11) or blurred-glass fallback for the
            // transparent frameless window; both need the translucent layers
            // the ui-web CSS paints behind them.
            #[cfg(windows)]
            {
                use tauri::Manager;
                use window_vibrancy::{apply_acrylic, apply_blur};
                let win = app.get_webview_window("main").expect("main window");
                let _ = apply_acrylic(&win, None).or_else(|_| apply_blur(&win, None));
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![refresh_dashboard, day_detail])
}

pub fn run() {
    build_app()
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;
    use std::collections::BTreeMap;
    use tokenmon::aggregate::Aggregate;

    fn sample_aggregate() -> Aggregate {
        use tokenmon::record::Period;
        let mut period = Period::default();
        period.total_tokens = 1_000_000;
        period.cost_usd = 12.34;
        period.clients.insert("claude".into(), 600_000);
        period.clients.insert("codex".into(), 400_000);
        let mut daily = BTreeMap::new();
        let mut day = tokenmon::record::DayTotal::default();
        day.tokens = 50_000;
        day.cost = 0.6;
        day.clients.insert("claude".into(), 30_000);
        day.clients.insert("codex".into(), 20_000);
        day.models.insert("claude-x".into(), 50_000);
        day.model_costs.insert("claude-x".into(), 0.6);
        daily.insert("2026-08-28".to_string(), day);
        Aggregate {
            totals: tokenmon::aggregate::FleetPeriods {
                today: period.clone(),
                month: period.clone(),
                all_time: period,
            },
            fleet_daily: daily,
            devices: vec![],
        }
    }

    #[test]
    fn kpi_view_reports_tokens_and_cost() {
        let view = kpi_view(&sample_aggregate().totals.today);
        assert_eq!(view.tokens, 1_000_000);
        assert_eq!(view.cost, 12.34);
    }

    #[test]
    fn clients_view_lists_keys_sorted_by_tokens_without_cost() {
        let view = clients_view(&sample_aggregate());
        assert_eq!(view.today.len(), 2);
        assert_eq!(view.today[0].name, "claude");
        assert_eq!(view.today[0].tokens, 600_000);
    }

    #[test]
    fn status_view_splits_level_from_mirror() {
        let pass = fleet::PassStatus {
            text: "已更新 18:55 · 镜像失败: occupied".into(),
            store_ok: true,
            mirror: MirrorOutcome::Failed("occupied".into()),
        };
        let view = StatusView::from(&pass);
        assert_eq!(view.level, StatusLevel::Ok);
        assert_eq!(view.mirror.state, "failed");
        assert_eq!(view.mirror.message.as_deref(), Some("occupied"));
    }

    #[test]
    fn day_views_render_iso_dates() {
        let agg = sample_aggregate();
        let series = TrendData::collect(&agg.fleet_daily, 30, NaiveDate::from_ymd_opt(2026, 8, 28).unwrap());
        let views = day_views(&series);
        assert!(views.iter().any(|d| d.date == "2026-08-28"));
    }

    #[test]
    fn day_detail_view_lists_models_and_clients_for_one_day() {
        let agg = sample_aggregate();
        let view = day_detail_view(&agg, "2026-08-28");
        assert_eq!(view.date, "2026-08-28");
        assert_eq!(view.models.len(), 1);
        assert_eq!(view.models[0].model, "claude-x");
        assert_eq!(view.models[0].tokens, 50_000);
        assert_eq!(view.models[0].cost, 0.6);
        assert_eq!(view.clients.len(), 2);
        assert_eq!(view.clients[0].name, "claude", "sorted by tokens desc");
        let empty = day_detail_view(&agg, "2026-01-01");
        assert!(empty.models.is_empty(), "unknown day yields empty rows");
        assert!(empty.clients.is_empty());
    }
}