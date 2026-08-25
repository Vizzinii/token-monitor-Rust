//! M2 single-host TUI: summary header + a today/month/allTime table, with a
//! 60s collection tick reusing the same `collect` path as `collect --once`.

use std::time::{Duration, Instant};

use chrono::Local;
use crossterm::event::{self, Event, KeyCode, KeyEventKind};
use ratatui::layout::{Constraint, Layout};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Line;
use ratatui::widgets::{Block, Borders, Cell, Paragraph, Row, Table};
use ratatui::{init, restore, Frame};
use tokio::runtime::Runtime;

use crate::config::Config;
use crate::record::DeviceRecord;
use crate::scan::collect_device_record;
use crate::store::write_device_file;

/// Poll cadence for key events; keeps q/r responsive between scans.
const EVENT_POLL: Duration = Duration::from_millis(250);

#[derive(Debug)]
struct App {
    record: Option<DeviceRecord>,
    /// Status line text: "updated 13:04:05" / "scan failed: ..." / etc.
    status: String,
    next_scan_at: Instant,
    interval: Duration,
}

/// Runs the TUI until the user quits. Scans run inline on the event loop, so
/// a tick blocks rendering for the duration of the scan (~30s on big logs);
/// M2 keeps this simple on purpose.
pub fn run(cfg: Config, interval_secs: u64) -> Result<(), String> {
    let rt = Runtime::new().map_err(|e| format!("tokio runtime: {e}"))?;
    let mut app = App {
        record: None,
        status: "initializing…".to_string(),
        next_scan_at: Instant::now(),
        interval: Duration::from_secs(interval_secs),
    };
    refresh(&cfg, &rt, &mut app);

    let mut terminal = init();
    let result = loop {
        let _ = terminal.draw(|frame| render(frame, &cfg, &app));
        if Instant::now() >= app.next_scan_at {
            refresh(&cfg, &rt, &mut app);
        }
        if event::poll(EVENT_POLL).map_err(|e| format!("event poll: {e}"))? {
            match event::read().map_err(|e| format!("event read: {e}"))? {
                Event::Key(key) if key.kind == KeyEventKind::Press => match key.code {
                    KeyCode::Char('q') => break Ok(()),
                    KeyCode::Char('r') => refresh(&cfg, &rt, &mut app),
                    _ => {}
                },
                _ => {}
            }
        }
    };
    restore();
    result
}

/// One collection tick: scan, write the local device file, update the app
/// state. Scan failures keep the previous record and surface in the status
/// line; a write failure after a successful scan is logged but not fatal.
fn refresh(cfg: &Config, rt: &Runtime, app: &mut App) {
    refresh_with(cfg, app, |cfg| rt.block_on(collect_device_record(cfg)));
}

fn refresh_with<F>(cfg: &Config, app: &mut App, scan: F)
where
    F: FnOnce(&Config) -> Result<DeviceRecord, String>,
{
    match scan(cfg) {
        Ok(record) => {
            app.record = Some(record);
            app.status = match write_device_file(app.record.as_ref().expect("just set"), &cfg.data_dir)
            {
                Ok(_) => format!("updated {}", Local::now().format("%H:%M:%S")),
                Err(err) => format!("scan ok, write failed: {err}"),
            };
        }
        Err(err) => {
            app.status = format!("scan failed: {err}");
        }
    }
    app.next_scan_at = Instant::now() + app.interval;
}

fn render(frame: &mut Frame, cfg: &Config, app: &App) {
    let areas = Layout::vertical([
        Constraint::Length(4),
        Constraint::Min(3),
        Constraint::Length(1),
    ])
    .split(frame.area());

    let header = match &app.record {
        Some(record) => vec![
            Line::from(format!(
                "tokenmon  {}  host={}  platform={}",
                record.device_id, record.hostname, record.platform
            )),
            Line::from(format!(
                "windows  today {} (ends {})  month {} (ends {})",
                record.period_windows.today.key,
                record.period_windows.today.ends_at,
                record.period_windows.month.key,
                record.period_windows.month.ends_at
            )),
        ],
        None => vec![Line::from(format!("tokenmon  device {}", cfg.hostname))],
    };
    frame.render_widget(
        Paragraph::new(header).block(Block::default().borders(Borders::BOTTOM)),
        areas[0],
    );

    if let Some(record) = &app.record {
        let period = |name: &'static str, p: &crate::record::Period| {
            Row::new(vec![
                Cell::from(name),
                Cell::from(fmt_tokens(p.total_tokens)),
                Cell::from(format!("{:.6}", p.cost_usd)),
                Cell::from(fmt_tokens(p.input)),
                Cell::from(fmt_tokens(p.output)),
                Cell::from(fmt_tokens(p.cache_read)),
                Cell::from(fmt_tokens(p.cache_write)),
            ])
        };
        let table = Table::new(
            vec![
                period("today", &record.today),
                period("month", &record.month),
                period("allTime", &record.all_time),
            ],
            [
                Constraint::Length(8),
                Constraint::Length(14),
                Constraint::Length(12),
                Constraint::Length(12),
                Constraint::Length(12),
                Constraint::Length(12),
                Constraint::Length(12),
            ],
        )
        .header(
            Row::new(vec![
                "window",
                "tokens",
                "costUsd",
                "input",
                "output",
                "cacheRead",
                "cacheWrite",
            ])
            .style(Style::default().add_modifier(Modifier::BOLD)),
        )
        .block(Block::default().borders(Borders::ALL).title("this host"));
        frame.render_widget(table, areas[1]);
    } else {
        frame.render_widget(
            Paragraph::new("first scan in progress…")
                .block(Block::default().borders(Borders::ALL).title("this host")),
            areas[1],
        );
    }

    let countdown = app
        .next_scan_at
        .saturating_duration_since(Instant::now())
        .as_secs();
    let footer = Line::from(vec![
        format!("{}   ", app.status).into(),
        format!("next scan in {countdown}s   ").into(),
        "q quit · r refresh".into(),
    ]);
    let style = if app.status.starts_with("scan failed") {
        Style::default().fg(Color::Red)
    } else {
        Style::default()
    };
    frame.render_widget(Paragraph::new(footer).style(style), areas[2]);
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
    use crate::record::{Period, PeriodWindows, Window, SCHEMA_VERSION};

    fn fake_record(device_id: &str, total: i64) -> DeviceRecord {
        DeviceRecord {
            schema_version: SCHEMA_VERSION,
            device_id: device_id.to_string(),
            hostname: "HOST".to_string(),
            platform: "win32-x64".to_string(),
            updated_at: "2026-08-25T09:00:00.000Z".to_string(),
            period_windows: PeriodWindows {
                today: Window {
                    key: "2026-08-25".to_string(),
                    ends_at: "2026-08-26T00:00:00.000Z".to_string(),
                },
                month: Window {
                    key: "2026-08".to_string(),
                    ends_at: "2026-09-01T00:00:00.000Z".to_string(),
                },
            },
            today: period_with(total),
            month: period_with(total * 10),
            all_time: period_with(total * 100),
        }
    }

    fn period_with(total: i64) -> Period {
        Period {
            total_tokens: total,
            cost_usd: total as f64 / 100.0,
            input: total / 2,
            output: total / 4,
            cache_read: total / 4,
            cache_write: 0,
            clients: Default::default(),
            models: Default::default(),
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

    #[test]
    fn refresh_success_updates_record_and_writes_file() {
        let cfg = cfg_with_temp_dir("success");
        let mut app = App {
            record: None,
            status: String::new(),
            next_scan_at: Instant::now(),
            interval: Duration::from_secs(60),
        };
        refresh_with(&cfg, &mut app, |_| Ok(fake_record("host-a", 100)));
        let record = app.record.as_ref().expect("record set");
        assert_eq!(record.today.total_tokens, 100);
        assert!(app.status.starts_with("updated "));
        let written = crate::store::read_device_files(&cfg.data_dir);
        assert_eq!(written.len(), 1);
        assert_eq!(written[0].device_id, "host-a");
        let _ = std::fs::remove_dir_all(&cfg.data_dir);
    }

    #[test]
    fn refresh_failure_keeps_previous_record_and_reports() {
        let cfg = cfg_with_temp_dir("failure");
        let mut app = App {
            record: Some(fake_record("host-a", 100)),
            status: String::new(),
            next_scan_at: Instant::now(),
            interval: Duration::from_secs(60),
        };
        refresh_with(&cfg, &mut app, |_| Err("tokscale exploded".to_string()));
        assert!(app.record.is_some(), "previous record retained");
        assert!(app.status.contains("scan failed: tokscale exploded"));
        let _ = std::fs::remove_dir_all(&cfg.data_dir);
    }

    #[test]
    fn refresh_reschedules_next_scan() {
        let cfg = cfg_with_temp_dir("reschedule");
        let mut app = App {
            record: None,
            status: String::new(),
            next_scan_at: Instant::now(),
            interval: Duration::from_secs(60),
        };
        let before = app.next_scan_at;
        refresh_with(&cfg, &mut app, |_| Ok(fake_record("host-a", 1)));
        assert!(app.next_scan_at > before);
        assert!(app.next_scan_at.duration_since(Instant::now()) >= Duration::from_secs(59));
        let _ = std::fs::remove_dir_all(&cfg.data_dir);
    }

    #[test]
    fn token_formatting_uses_thousands_separators() {
        assert_eq!(fmt_tokens(0), "0");
        assert_eq!(fmt_tokens(999), "999");
        assert_eq!(fmt_tokens(1_000), "1,000");
        assert_eq!(fmt_tokens(49_339_887), "49,339,887");
        assert_eq!(fmt_tokens(-12_345), "-12,345");
    }
}
