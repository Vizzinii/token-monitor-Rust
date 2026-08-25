//! M2/M3 TUI: fleet summary header, multi-host table with per-tool and
//! per-model views, and a 60s collection tick that reuses the `collect` path.
//! Expired hosts are excluded from the fleet totals and rendered grayed out.

use std::time::{Duration, Instant};

use chrono::Local;
use crossterm::event::{self, Event, KeyCode, KeyEventKind};
use ratatui::layout::{Constraint, Layout};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Line;
use ratatui::widgets::{Block, Borders, Cell, Paragraph, Row, Table};
use ratatui::{init, restore, Frame};
use tokio::runtime::Runtime;

use crate::aggregate::{aggregate_records, Aggregate, DeviceRow, FleetPeriods};
use crate::config::Config;
use crate::record::{DeviceRecord, Period};
use crate::scan::collect_device_record;
use crate::store::{self, MirrorOutcome};

/// Poll cadence for key events; keeps the keys responsive between scans.
const EVENT_POLL: Duration = Duration::from_millis(250);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum View {
    Hosts,
    Clients,
    Models,
}

impl View {
    fn next(self) -> Self {
        match self {
            View::Hosts => View::Clients,
            View::Clients => View::Models,
            View::Models => View::Hosts,
        }
    }

    fn label(self) -> &'static str {
        match self {
            View::Hosts => "hosts",
            View::Clients => "by client",
            View::Models => "by model",
        }
    }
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
            PeriodKey::Today => "today",
            PeriodKey::Month => "month",
            PeriodKey::AllTime => "allTime",
        }
    }
}

#[derive(Debug)]
struct App {
    /// Static self description for the header, e.g. "vizzinitx3-53c71c host=…".
    self_label: String,
    aggregate: Option<Aggregate>,
    /// Status line text: "updated 13:04:05" / "scan failed: ..." / etc.
    status: String,
    next_scan_at: Instant,
    interval: Duration,
    view: View,
    period: PeriodKey,
}

impl App {
    fn fleet_period<'a>(&self, totals: &'a FleetPeriods) -> &'a Period {
        match self.period {
            PeriodKey::Today => &totals.today,
            PeriodKey::Month => &totals.month,
            PeriodKey::AllTime => &totals.all_time,
        }
    }

    fn device_period<'a>(&self, row: &'a DeviceRow) -> &'a Period {
        match self.period {
            PeriodKey::Today => &row.today,
            PeriodKey::Month => &row.month,
            PeriodKey::AllTime => &row.all_time,
        }
    }
}

/// Runs the TUI until the user quits. Scans run inline on the event loop, so
/// a tick blocks rendering for the duration of the scan (~30s on big logs);
/// kept simple on purpose for now.
pub fn run(cfg: Config, interval_secs: u64) -> Result<(), String> {
    let rt = Runtime::new().map_err(|e| format!("tokio runtime: {e}"))?;
    let mut app = App {
        self_label: format!(
            "{} host={} platform={}",
            cfg_fingerprint_label(&cfg),
            cfg.hostname,
            cfg.platform
        ),
        aggregate: None,
        status: "initializing…".to_string(),
        next_scan_at: Instant::now(),
        interval: Duration::from_secs(interval_secs),
        view: View::Hosts,
        period: PeriodKey::Today,
    };
    refresh(&cfg, &rt, &mut app);

    let mut terminal = init();
    let result = loop {
        let _ = terminal.draw(|frame| render(frame, &app));
        if Instant::now() >= app.next_scan_at {
            refresh(&cfg, &rt, &mut app);
        }
        if event::poll(EVENT_POLL).map_err(|e| format!("event poll: {e}"))? {
            match event::read().map_err(|e| format!("event read: {e}"))? {
                Event::Key(key) if key.kind == KeyEventKind::Press => match key.code {
                    KeyCode::Char('q') => break Ok(()),
                    KeyCode::Char('r') => refresh(&cfg, &rt, &mut app),
                    KeyCode::Tab => app.view = app.view.next(),
                    KeyCode::Char('1') => app.period = PeriodKey::Today,
                    KeyCode::Char('2') => app.period = PeriodKey::Month,
                    KeyCode::Char('3') => app.period = PeriodKey::AllTime,
                    _ => {}
                },
                _ => {}
            }
        }
    };
    restore();
    result
}

fn cfg_fingerprint_label(cfg: &Config) -> String {
    format!(
        "{}-{}",
        crate::record::device_id_from_hostname(&cfg.hostname),
        cfg.fingerprint
    )
}

/// One collection tick: scan, write the local device file, then aggregate
/// every device file on disk (self included). Scan failures keep the previous
/// state and surface in the status line; aggregation always reflects what is
/// currently on disk.
fn refresh(cfg: &Config, rt: &Runtime, app: &mut App) {
    refresh_with(cfg, app, |cfg| rt.block_on(collect_device_record(cfg)));
}

fn refresh_with<F>(cfg: &Config, app: &mut App, scan: F)
where
    F: FnOnce(&Config) -> Result<DeviceRecord, String>,
{
    match scan(cfg) {
        Ok(record) => {
            let now = Local::now().format("%H:%M:%S");
            app.status = match store::persist(&record, &cfg.data_dir, cfg.netdisk_dir.as_deref()) {
                Ok((_, MirrorOutcome::Written)) => format!("updated {now} · mirrored"),
                Ok((_, MirrorOutcome::Failed(msg))) => {
                    format!("updated {now} · mirror failed: {msg}")
                }
                Ok(_) => format!("updated {now}"),
                Err(err) => format!("scan ok, write failed: {err}"),
            };
        }
        Err(err) => {
            app.status = format!("scan failed: {err}");
        }
    }
    let now_ms = chrono::Utc::now().timestamp_millis();
    // The fleet is the local data dir plus the shared netdisk mirror dir
    // (when configured): other hosts' records arrive through the mirror.
    let mut dirs: Vec<&std::path::Path> = vec![cfg.data_dir.as_path()];
    if let Some(netdisk) = cfg.netdisk_dir.as_deref() {
        dirs.push(netdisk);
    }
    let records = store::read_device_files_from(&dirs);
    app.aggregate = Some(aggregate_records(&records, now_ms));
    app.next_scan_at = Instant::now() + app.interval;
}

fn render(frame: &mut Frame, app: &App) {
    let areas = Layout::vertical([
        Constraint::Length(4),
        Constraint::Min(3),
        Constraint::Length(1),
    ])
    .split(frame.area());

    let mut header = vec![Line::from(app.self_label.clone())];
    if let Some(agg) = &app.aggregate {
        header.push(Line::from(format!(
            "fleet tokens  today {} · month {} · allTime {}",
            fmt_tokens(agg.totals.today.total_tokens),
            fmt_tokens(agg.totals.month.total_tokens),
            fmt_tokens(agg.totals.all_time.total_tokens),
        )));
        header.push(Line::from(format!(
            "fleet cost    today ${:.6} · month ${:.6} · allTime ${:.6}",
            agg.totals.today.cost_usd,
            agg.totals.month.cost_usd,
            agg.totals.all_time.cost_usd,
        )));
    } else {
        header.push(Line::from("first scan in progress…"));
    }
    frame.render_widget(
        Paragraph::new(header).block(Block::default().borders(Borders::BOTTOM)),
        areas[0],
    );

    match &app.aggregate {
        Some(agg) => render_view(frame, app, agg, areas[1]),
        None => frame.render_widget(
            Paragraph::new("waiting for first aggregate…")
                .block(Block::default().borders(Borders::ALL).title("fleet")),
            areas[1],
        ),
    }

    let countdown = app
        .next_scan_at
        .saturating_duration_since(Instant::now())
        .as_secs();
    let footer = Line::from(vec![
        format!("{}   ", app.status).into(),
        format!("next scan in {countdown}s   ").into(),
        "q quit · r refresh · tab view · 1/2/3 period".into(),
    ]);
    let style = if app.status.starts_with("scan failed") {
        Style::default().fg(Color::Red)
    } else {
        Style::default()
    };
    frame.render_widget(Paragraph::new(footer).style(style), areas[2]);
}

fn render_view(frame: &mut Frame, app: &App, agg: &Aggregate, area: ratatui::layout::Rect) {
    let title = format!("{} · {}", app.view.label(), app.period.label());
    if agg.devices.is_empty() {
        let empty = Paragraph::new("no device records found — run `tokenmon collect --once` or wait for the next scan")
            .block(Block::default().borders(Borders::ALL).title(title));
        frame.render_widget(empty, area);
        return;
    }
    match app.view {
        View::Hosts => {
            let gray = Style::default().fg(Color::DarkGray);
            let now_ms = chrono::Utc::now().timestamp_millis();
            // Busiest host first; tie-break keeps the order stable between ticks.
            let mut rows: Vec<&DeviceRow> = agg.devices.iter().collect();
            rows.sort_by(|a, b| {
                app.device_period(b)
                    .total_tokens
                    .cmp(&app.device_period(a).total_tokens)
                    .then_with(|| a.device_id.cmp(&b.device_id))
            });
            let row_total: i64 = rows.iter().map(|d| app.device_period(d).total_tokens).sum();
            let table_rows = rows.into_iter().map(|d| {
                let period = app.device_period(d);
                let mut row = Row::new(vec![
                    Cell::from(display_name(d)),
                    Cell::from(fmt_tokens(period.total_tokens)),
                    Cell::from(format!("{:.6}", period.cost_usd)),
                    Cell::from(age_str(&d.updated_at, now_ms)),
                    Cell::from(share_bar(period.total_tokens, row_total, 12)),
                ]);
                if d.today_expired {
                    row = row.style(gray);
                }
                row
            });
            let table = Table::new(
                table_rows,
                [
                    Constraint::Length(24),
                    Constraint::Length(14),
                    Constraint::Length(14),
                    Constraint::Length(16),
                    Constraint::Length(12),
                ],
            )
            .header(
                Row::new(vec!["host", "tokens", "costUsd", "updated", "share"])
                    .style(Style::default().add_modifier(Modifier::BOLD)),
            )
            .block(Block::default().borders(Borders::ALL).title(title));
            frame.render_widget(table, area);
        }
        View::Clients | View::Models => {
            let period = app.fleet_period(&agg.totals);
            let map = if app.view == View::Clients {
                &period.clients
            } else {
                &period.models
            };
            let mut entries: Vec<(&String, &i64)> = map.iter().collect();
            entries.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
            let total = period.total_tokens;
            let rows = entries.into_iter().map(|(key, tokens)| {
                let share = if total > 0 {
                    format!("{:.1}%", *tokens as f64 / total as f64 * 100.0)
                } else {
                    "-".to_string()
                };
                Row::new(vec![
                    Cell::from(key.clone()),
                    Cell::from(fmt_tokens(*tokens)),
                    Cell::from(format!("{} {}", share, share_bar(*tokens, total, 10))),
                ])
            });
            let table = Table::new(
                rows,
                [
                    Constraint::Length(28),
                    Constraint::Length(14),
                    Constraint::Length(22),
                ],
            )
            .header(
                Row::new(vec![
                    if app.view == View::Clients {
                        "client"
                    } else {
                        "model"
                    },
                    "tokens",
                    "share",
                ])
                .style(Style::default().add_modifier(Modifier::BOLD)),
            )
            .block(Block::default().borders(Borders::ALL).title(title));
            frame.render_widget(table, area);
        }
    }
}

/// Text bar of `width` cells showing `tokens/total` as a share, e.g. the
/// per-row 柱状图 column: `███░░░░░░░`.
fn share_bar(tokens: i64, total: i64, width: usize) -> String {
    let fill = if total > 0 {
        ((tokens.max(0) as f64 / total as f64) * width as f64).round() as usize
    } else {
        0
    };
    let fill = fill.min(width);
    "█".repeat(fill) + &"░".repeat(width - fill)
}

fn display_name(row: &DeviceRow) -> String {
    if row.hostname.is_empty() {
        row.device_id.clone()
    } else {
        row.hostname.clone()
    }
}

fn age_str(updated_at: &str, now_ms: i64) -> String {
    let Some(ms) = chrono::DateTime::parse_from_rfc3339(updated_at)
        .ok()
        .map(|dt| dt.timestamp_millis())
    else {
        return "?".to_string();
    };
    let secs = (now_ms - ms).max(0) / 1000;
    if secs < 60 {
        format!("{secs}s ago")
    } else if secs < 3600 {
        format!("{}m ago", secs / 60)
    } else if secs < 86400 {
        format!("{}h ago", secs / 3600)
    } else {
        format!("{}d ago", secs / 86400)
    }
}

fn fmt_tokens(n: i64) -> String {
    let sign = if n < 0 { "-" } else { "" };
    let digits = n.abs().to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    format!("{sign}{out}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::record::{PeriodWindows, Window, SCHEMA_VERSION};
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    fn fake_record(device_id: &str, updated_at: &str, today_ends_at: &str) -> DeviceRecord {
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
            today: period_with(device_id, 100),
            month: period_with(device_id, 1000),
            all_time: period_with(device_id, 10000),
        }
    }

    fn period_with(client: &str, total: i64) -> Period {
        Period {
            total_tokens: total,
            cost_usd: total as f64 / 100.0,
            input: total / 2,
            output: total / 4,
            cache_read: total / 4,
            cache_write: 0,
            clients: [(client.to_string(), total)].into_iter().collect(),
            models: BTreeMap::new(),
        }
    }

    fn cfg_with_temp_dir(name: &str) -> Config {
        let dir = std::env::temp_dir().join(format!("tokenmon-tui-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Config {
            data_dir: dir,
            ..Default::default()
        }
    }

    /// A config whose netdisk mirror dir exists and is separate from the data
    /// dir — the "two machines, one shared folder" layout of M5.
    fn cfg_with_netdisk(name: &str) -> (Config, PathBuf) {
        let dir = std::env::temp_dir().join(format!("tokenmon-tui-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let netdisk = std::env::temp_dir().join(format!("tokenmon-tui-netdisk-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&netdisk);
        std::fs::create_dir_all(&netdisk).unwrap();
        let cfg = Config {
            data_dir: dir,
            netdisk_dir: Some(netdisk.clone()),
            ..Default::default()
        };
        (cfg, netdisk)
    }

    fn test_app(aggregate: Option<Aggregate>) -> App {
        App {
            self_label: "test-abc123 host=TEST platform=win32-x64".to_string(),
            aggregate,
            status: "updated 12:00:00".to_string(),
            next_scan_at: Instant::now() + Duration::from_secs(60),
            interval: Duration::from_secs(60),
            view: View::Hosts,
            period: PeriodKey::Today,
        }
    }

    fn render_to_buffer(app: &App, width: u16, height: u16) -> ratatui::buffer::Buffer {
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| render(frame, app)).unwrap();
        terminal.backend().buffer().clone()
    }

    fn buffer_text(buffer: &ratatui::buffer::Buffer) -> String {
        let mut text = String::new();
        for y in 0..buffer.area.height {
            for x in 0..buffer.area.width {
                text.push_str(buffer[(x, y)].symbol());
            }
            text.push('\n');
        }
        text
    }

    fn find_row_with(buffer: &ratatui::buffer::Buffer, needle: &str) -> Option<u16> {
        (0..buffer.area.height).find(|&y| {
            let mut row = String::new();
            for x in 0..buffer.area.width {
                row.push_str(buffer[(x, y)].symbol());
            }
            row.contains(needle)
        })
    }

    /// 2026-08-25T10:00:00Z — "now" for the crafted records.
    const NOW_MS: i64 = 1_787_652_000_000;

    fn acceptance_aggregate() -> Aggregate {
        // host-a fresh, host-b with an already-closed today window.
        let fresh = fake_record("host-a", "2026-08-25T09:59:00.000Z", "2026-08-26T00:00:00.000Z");
        let expired = fake_record("host-b", "2026-08-24T09:00:00.000Z", "2026-08-25T00:00:00.000Z");
        aggregate_records(&[fresh, expired], NOW_MS)
    }

    #[test]
    fn refresh_success_updates_record_and_writes_file() {
        let cfg = cfg_with_temp_dir("success");
        let mut app = test_app(None);
        refresh_with(&cfg, &mut app, |_| Ok(fake_record("host-a", "2026-08-25T09:00:00.000Z", "2026-08-26T00:00:00.000Z")));
        assert!(app.status.starts_with("updated "));
        let agg = app.aggregate.expect("aggregate built from disk");
        assert_eq!(agg.devices.len(), 1);
        assert_eq!(agg.devices[0].device_id, "host-a");
        assert_eq!(agg.totals.today.total_tokens, 100);
        let _ = std::fs::remove_dir_all(&cfg.data_dir);
    }

    #[test]
    fn refresh_failure_keeps_previous_record_and_reports() {
        let cfg = cfg_with_temp_dir("failure");
        let mut app = test_app(None);
        refresh_with(&cfg, &mut app, |_| Err("tokscale exploded".to_string()));
        assert!(app.status.contains("scan failed: tokscale exploded"));
        let _ = std::fs::remove_dir_all(&cfg.data_dir);
    }

    #[test]
    fn refresh_reports_mirror_failure_without_failing_scan() {
        let mut cfg = cfg_with_temp_dir("mirrorfail");
        let netdisk = std::env::temp_dir().join(format!("tokenmon-tui-net-{}", std::process::id()));
        let _ = std::fs::remove_file(&netdisk);
        std::fs::write(&netdisk, "not a directory").unwrap();
        cfg.netdisk_dir = Some(netdisk.clone());
        let mut app = test_app(None);
        refresh_with(&cfg, &mut app, |_| Ok(fake_record("host-a", "2026-08-25T09:00:00.000Z", "2026-08-26T00:00:00.000Z")));
        // A broken mirror must surface in the status line without failing the
        // tick: the local write stands and the aggregate still builds.
        assert!(app.status.contains("mirror failed"), "status: {}", app.status);
        assert!(!app.status.contains("scan failed"));
        assert!(app.aggregate.is_some());
        let _ = std::fs::remove_dir_all(&cfg.data_dir);
        let _ = std::fs::remove_file(&netdisk);
    }

    #[test]
    fn refresh_reschedules_next_scan() {
        let cfg = cfg_with_temp_dir("reschedule");
        let mut app = test_app(None);
        let before = app.next_scan_at;
        refresh_with(&cfg, &mut app, |_| Ok(fake_record("host-a", "2026-08-25T09:00:00.000Z", "2026-08-26T00:00:00.000Z")));
        assert!(app.next_scan_at > before);
        assert!(app.next_scan_at.duration_since(Instant::now()) >= Duration::from_secs(59));
        let _ = std::fs::remove_dir_all(&cfg.data_dir);
    }

    #[test]
    fn hosts_view_excludes_expired_from_fleet_and_grays_row() {
        let app = test_app(Some(acceptance_aggregate()));
        let buffer = render_to_buffer(&app, 100, 12);
        let text = buffer_text(&buffer);

        // Fleet totals count only the fresh host (today 100 = 1.00 cost).
        assert!(text.contains("today 100"), "fleet today total in header:\n{text}");
        assert!(text.contains("$1.000000"), "fleet today cost in header:\n{text}");
        // allTime never expires: both hosts counted.
        assert!(text.contains("allTime 20,000"));

        // The expired host is still listed but grayed out.
        let expired_y = find_row_with(&buffer, "host-b").expect("expired host row rendered");
        let row_has_gray = (0..buffer.area.width)
            .any(|x| buffer[(x, expired_y)].style().fg == Some(Color::DarkGray));
        assert!(row_has_gray, "expired host row must render grayed");

        let fresh_y = find_row_with(&buffer, "host-a").expect("fresh host row rendered");
        let fresh_gray = (0..buffer.area.width)
            .any(|x| buffer[(x, fresh_y)].style().fg == Some(Color::DarkGray));
        assert!(!fresh_gray, "fresh host row must not be grayed");
    }

    #[test]
    fn clients_view_lists_keys_sorted_by_tokens() {
        let mut app = test_app(Some(acceptance_aggregate()));
        app.view = View::Clients;
        // Give the fresh host a two-client today so sorting is observable.
        if let Some(agg) = &mut app.aggregate {
            agg.totals.today.clients.insert("zcode".to_string(), 60);
            agg.totals.today.clients.insert("codex".to_string(), 40);
            agg.totals.today.total_tokens = 100;
        }
        let buffer = render_to_buffer(&app, 100, 12);
        let text = buffer_text(&buffer);
        let zcode = text.find("zcode").expect("zcode row");
        let codex = text.find("codex").expect("codex row");
        assert!(zcode < codex, "higher-token client first:\n{text}");
        assert!(text.contains("60.0%"), "share column:\n{text}");
    }

    #[test]
    fn period_switch_changes_displayed_window() {
        let mut app = test_app(Some(acceptance_aggregate()));
        app.period = PeriodKey::Month;
        let buffer = render_to_buffer(&app, 100, 12);
        let text = buffer_text(&buffer);
        assert!(text.contains("hosts · month"), "table title:\n{text}");
        assert!(text.contains("1,000"), "month tokens per host:\n{text}");

        app.period = PeriodKey::AllTime;
        let buffer = render_to_buffer(&app, 100, 12);
        let text = buffer_text(&buffer);
        assert!(text.contains("hosts · allTime"), "table title:\n{text}");
        assert!(text.contains("10,000"), "allTime tokens per host:\n{text}");
    }

    #[test]
    fn token_formatting_uses_thousands_separators() {
        assert_eq!(fmt_tokens(0), "0");
        assert_eq!(fmt_tokens(999), "999");
        assert_eq!(fmt_tokens(1_000), "1,000");
        assert_eq!(fmt_tokens(49_339_887), "49,339,887");
        assert_eq!(fmt_tokens(-12_345), "-12,345");
    }

    #[test]
    fn fleet_reads_netdisk_mirror_and_includes_remote_host() {
        // host-b is the "other machine": it exists only as a mirror file in
        // the shared netdisk dir, never in this host's local data dir.
        let (cfg, netdisk) = cfg_with_netdisk("fleetunion");
        std::fs::write(
            netdisk.join("host-b.json"),
            serde_json::to_string(&fake_record(
                "host-b",
                "2026-08-25T09:59:00.000Z",
                "2026-08-26T00:00:00.000Z",
            ))
            .unwrap(),
        )
        .unwrap();
        let mut app = test_app(None);
        refresh_with(&cfg, &mut app, |_| {
            Ok(fake_record("host-a", "2026-08-25T10:00:00.000Z", "2026-08-26T00:00:00.000Z"))
        });
        let agg = app.aggregate.as_ref().expect("aggregate built");
        assert_eq!(agg.devices.len(), 2, "self + remote host via mirror");
        assert_eq!(agg.totals.today.total_tokens, 200, "remote host counted in fleet totals");
        assert_eq!(agg.totals.month.total_tokens, 2000);
        let buffer = render_to_buffer(&app, 100, 12);
        let text = buffer_text(&buffer);
        assert!(text.contains("host-b"), "remote host row rendered:\n{text}");
        assert!(text.contains("today 200"), "fleet header includes remote host:\n{text}");
        let _ = std::fs::remove_dir_all(&cfg.data_dir);
        let _ = std::fs::remove_dir_all(&netdisk);
    }

    #[test]
    fn stale_remote_host_shows_minutes_ago() {
        let (cfg, netdisk) = cfg_with_netdisk("stale");
        // The remote host's last mirror is 5 minutes old — the "offline side".
        let five_min_ago = (chrono::Utc::now() - chrono::Duration::minutes(5))
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        std::fs::write(
            netdisk.join("host-b.json"),
            serde_json::to_string(&fake_record("host-b", &five_min_ago, "2026-08-26T00:00:00.000Z"))
                .unwrap(),
        )
        .unwrap();
        let mut app = test_app(None);
        refresh_with(&cfg, &mut app, |_| {
            Ok(fake_record("host-a", &five_min_ago, "2026-08-26T00:00:00.000Z"))
        });
        let buffer = render_to_buffer(&app, 100, 12);
        let text = buffer_text(&buffer);
        assert!(text.contains("5m ago"), "stale host shows minutes ago:\n{text}");
        let _ = std::fs::remove_dir_all(&cfg.data_dir);
        let _ = std::fs::remove_dir_all(&netdisk);
    }

    #[test]
    fn hosts_view_sorts_busiest_host_first() {
        let mut agg = acceptance_aggregate();
        if let Some(device) = agg.devices.iter_mut().find(|d| d.device_id == "host-b") {
            device.today.total_tokens = 1000;
        }
        let app = test_app(Some(agg));
        let buffer = render_to_buffer(&app, 100, 12);
        let y_a = find_row_with(&buffer, "host-a").expect("host-a row");
        let y_b = find_row_with(&buffer, "host-b").expect("host-b row");
        assert!(y_b < y_a, "busier host must render first");
    }

    #[test]
    fn empty_fleet_renders_guidance_message() {
        let app = test_app(Some(Aggregate::default()));
        let buffer = render_to_buffer(&app, 100, 8);
        let text = buffer_text(&buffer);
        assert!(text.contains("no device records found"), "guidance shown:\n{text}");
    }

    #[test]
    fn hosts_view_renders_share_bar_column() {
        let app = test_app(Some(acceptance_aggregate()));
        let buffer = render_to_buffer(&app, 100, 12);
        let text = buffer_text(&buffer);
        assert!(text.contains('█'), "share bar rendered in hosts view:\n{text}");
        assert!(text.contains('░'), "share bar has empty cells:\n{text}");
    }
}
