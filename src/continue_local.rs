//! Live Continue (continue.dev) usage merge — the second documented
//! local-parse exception after trae_local's snapshot merge (see PLAN.md).
//!
//! tokscale-core has no Continue source, so usage from the Continue
//! VS Code/JetBrains extension never enters the scan. Continue records every
//! generation request under `~/.continue/dev_data/`, twice:
//!
//! * `devdata.sqlite`, table `tokens_generated` — one row per request
//!   (model, provider, tokens_generated, tokens_prompt, timestamp), the
//!   timestamp being `CURRENT_TIMESTAMP`-style "YYYY-MM-DD HH:MM:SS" UTC text;
//! * `<schema>/tokensGenerated.jsonl` (e.g. `0.2.0/`) — one JSON line per
//!   request with RFC3339 millisecond UTC timestamps.
//!
//! The streams overlap (the same events, sqlite at second granularity), and
//! the sqlite table additionally holds pre-JSONL history, so both are read
//! and merged with a dedup on (unix_second, model, provider, prompt,
//! generated). Reading either side alone miscounts; skipping the dedup
//! double-counts the overlap.
//!
//! Rows are per-request increments: input = prompt tokens, output = generated
//! tokens (Continue exposes no cache/reasoning split). Zero-output rows are
//! real consumption too — autocomplete and failed requests are still billed
//! for the prompt — and are kept.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::BufRead;
use std::path::{Path, PathBuf};

use chrono::{DateTime, TimeZone, Utc};
use tokscale_core::{
    ClientContribution, DailyContribution, DailyTotals, GraphResult, TokenBreakdown,
};

use crate::config;
use crate::pricing::{self, ModelPrice};

/// Client id the merged rows contribute under.
pub const CLIENT: &str = "continue";

/// One generation request, identical shape in both backing stores.
#[derive(Debug, Clone)]
struct Event {
    at: DateTime<Utc>,
    model: String,
    provider: String,
    prompt: i64,
    generated: i64,
}

impl Event {
    /// Cross-format identity of one request. sqlite timestamps carry only
    /// seconds, so the key does too; two genuinely distinct requests with
    /// identical model/prompt/output inside the same second collapse — an
    /// accepted, negligible under-count set against a certain double-count.
    fn dedup_key(&self) -> String {
        format!(
            "{}|{}|{}|{}|{}",
            self.at.timestamp(),
            self.model,
            self.provider,
            self.prompt,
            self.generated
        )
    }
}

#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct JsonlRecord {
    timestamp: String,
    #[serde(default)]
    model: String,
    #[serde(default)]
    provider: String,
    #[serde(default)]
    prompt_tokens: i64,
    #[serde(default)]
    generated_tokens: i64,
}

/// Merges Continue usage into the graph as `continue` contributions. Honors
/// an explicit `--clients` filter. Returns true when days were appended; a
/// machine without `~/.continue` is the normal false path and stays silent.
pub fn apply(
    graph: &mut GraphResult,
    prices: Option<&HashMap<String, ModelPrice>>,
    clients_filter: Option<&[String]>,
) -> bool {
    if let Some(list) = clients_filter {
        if !list.iter().any(|c| c == CLIENT) {
            return false;
        }
    }
    let dev_data = config::home_root_dir().join(".continue").join("dev_data");
    apply_from(&dev_data, graph, prices)
}

/// Merge from an explicit dev_data dir, so tests can inject a temp tree.
fn apply_from(
    dev_data: &Path,
    graph: &mut GraphResult,
    prices: Option<&HashMap<String, ModelPrice>>,
) -> bool {
    let mut events = Vec::new();
    let mut seen = HashSet::new();
    let jsonl = read_jsonl_streams(dev_data, &mut events, &mut seen);
    let sqlite = read_sqlite(&dev_data.join("devdata.sqlite"), &mut events, &mut seen);
    if events.is_empty() {
        return false;
    }
    let days = group_by_day(&events, prices);
    let tokens: i64 = days.iter().map(|day| day.totals.tokens).sum();
    eprintln!(
        "[tokenmon] continue: merged {} unique requests (jsonl {jsonl}, sqlite {sqlite}) \
         into {} day(s), {tokens} tokens",
        events.len(),
        days.len()
    );
    graph.contributions.extend(days);
    true
}

/// The schema-versioned subdirectories of dev_data (`0.2.0`, …). A missing
/// dir is the no-Continue case and yields nothing.
fn schema_dirs(dev_data: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dev_data) else {
        return Vec::new();
    };
    let mut dirs: Vec<PathBuf> = entries
        .flatten()
        .filter(|entry| entry.file_type().map(|t| t.is_dir()).unwrap_or(false))
        .map(|entry| entry.path())
        .collect();
    dirs.sort();
    dirs
}

/// Reads `tokensGenerated.jsonl` from every schema dir (plus dev_data itself,
/// in case a future version drops the subdirectory). Malformed lines are
/// counted and warned once per file, never fatal. Returns events added.
fn read_jsonl_streams(dev_data: &Path, out: &mut Vec<Event>, seen: &mut HashSet<String>) -> usize {
    let mut added = 0;
    let mut dirs = schema_dirs(dev_data);
    dirs.push(dev_data.to_path_buf());
    for dir in dirs {
        let path = dir.join("tokensGenerated.jsonl");
        let Ok(file) = std::fs::File::open(&path) else {
            continue;
        };
        let mut bad = 0;
        for line in std::io::BufReader::new(file).lines() {
            let Ok(line) = line else { bad += 1; continue };
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let record = match serde_json::from_str::<JsonlRecord>(line) {
                Ok(record) => record,
                Err(_) => {
                    bad += 1;
                    continue;
                }
            };
            let at = match DateTime::parse_from_rfc3339(&record.timestamp) {
                Ok(at) => at.with_timezone(&Utc),
                Err(_) => {
                    bad += 1;
                    continue;
                }
            };
            let event = Event {
                at,
                model: record.model,
                provider: record.provider,
                prompt: record.prompt_tokens,
                generated: record.generated_tokens,
            };
            if seen.insert(event.dedup_key()) {
                out.push(event);
                added += 1;
            }
        }
        if bad > 0 {
            eprintln!(
                "[tokenmon] continue: skipped {bad} malformed line(s) in {}",
                path.display()
            );
        }
    }
    added
}

/// Reads the sqlite store. Any failure — missing file, locked database,
/// changed schema — degrades to "no rows": current Continue versions write
/// the same requests to the JSONL stream anyway.
fn read_sqlite(path: &Path, out: &mut Vec<Event>, seen: &mut HashSet<String>) -> usize {
    if !path.is_file() {
        return 0;
    }
    let conn = match rusqlite::Connection::open_with_flags(
        path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    ) {
        Ok(conn) => conn,
        Err(err) => {
            eprintln!("[tokenmon] continue: devdata.sqlite unreadable, ignoring: {err}");
            return 0;
        }
    };
    let mut stmt = match conn.prepare(
        "SELECT model, provider, tokens_generated, tokens_prompt, timestamp FROM tokens_generated",
    ) {
        Ok(stmt) => stmt,
        Err(err) => {
            eprintln!("[tokenmon] continue: tokens_generated query failed, ignoring: {err}");
            return 0;
        }
    };
    let rows = match stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, i64>(2)?,
            row.get::<_, i64>(3)?,
            row.get::<_, String>(4)?,
        ))
    }) {
        Ok(rows) => rows,
        Err(err) => {
            eprintln!("[tokenmon] continue: tokens_generated rows failed, ignoring: {err}");
            return 0;
        }
    };
    let mut added = 0;
    for row in rows {
        let Ok((model, provider, generated, prompt, ts)) = row else {
            continue;
        };
        let Ok(naive) = chrono::NaiveDateTime::parse_from_str(&ts, "%Y-%m-%d %H:%M:%S") else {
            continue;
        };
        let event = Event {
            at: Utc.from_utc_datetime(&naive),
            model,
            provider,
            prompt,
            generated,
        };
        if seen.insert(event.dedup_key()) {
            out.push(event);
            added += 1;
        }
    }
    added
}

/// Aggregates events into one contribution per local calendar day, one client
/// row per (model, provider). The day total is the sum of its rows, so the
/// per-key maps downstream close over `totalTokens` (hard rule 1).
fn group_by_day(
    events: &[Event],
    prices: Option<&HashMap<String, ModelPrice>>,
) -> Vec<DailyContribution> {
    group_by_day_in(events, prices, &chrono::Local)
}

/// Testable core: the same aggregation against an injected time zone, so
/// tests never depend on the machine's clock.
fn group_by_day_in<T: TimeZone>(
    events: &[Event],
    prices: Option<&HashMap<String, ModelPrice>>,
    tz: &T,
) -> Vec<DailyContribution>
where
    T::Offset: std::fmt::Display,
{
    // (date, model, provider) -> (input, output, messages)
    let mut cells: BTreeMap<(String, String, String), (i64, i64, i32)> = BTreeMap::new();
    for event in events {
        let date = event.at.with_timezone(tz).format("%Y-%m-%d").to_string();
        let cell = cells
            .entry((date, event.model.clone(), event.provider.clone()))
            .or_default();
        cell.0 += event.prompt.max(0);
        cell.1 += event.generated.max(0);
        cell.2 += 1;
    }
    let mut days: BTreeMap<String, Vec<ClientContribution>> = BTreeMap::new();
    for ((date, model, provider), (input, output, messages)) in cells {
        let cost = pricing::io_cost(&model, input, output, prices);
        days.entry(date).or_default().push(ClientContribution {
            client: CLIENT.to_string(),
            model_id: model,
            provider_id: provider,
            tokens: TokenBreakdown {
                input,
                output,
                cache_read: 0,
                cache_write: 0,
                reasoning: 0,
            },
            cost,
            messages,
        });
    }
    days.into_iter()
        .map(|(date, clients)| {
            let mut breakdown = TokenBreakdown {
                input: 0,
                output: 0,
                cache_read: 0,
                cache_write: 0,
                reasoning: 0,
            };
            let mut tokens = 0;
            let mut cost = 0.0;
            let mut messages = 0;
            for cc in &clients {
                breakdown.input += cc.tokens.input;
                breakdown.output += cc.tokens.output;
                tokens += cc.tokens.input + cc.tokens.output;
                cost += cc.cost;
                messages += cc.messages;
            }
            DailyContribution {
                date,
                totals: DailyTotals {
                    tokens,
                    cost,
                    messages,
                },
                intensity: 0,
                token_breakdown: breakdown,
                clients,
                active_time_ms: None,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::FixedOffset;

    fn tz_plus_8() -> FixedOffset {
        FixedOffset::east_opt(8 * 3600).unwrap()
    }

    fn temp_dev_data(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tokenmon-continue-test-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("0.2.0")).unwrap();
        dir
    }

    fn graph() -> GraphResult {
        GraphResult {
            meta: tokscale_core::GraphMeta {
                generated_at: String::new(),
                version: String::new(),
                date_range_start: String::new(),
                date_range_end: String::new(),
                processing_time_ms: 1,
            },
            summary: tokscale_core::DataSummary {
                total_tokens: 0,
                total_cost: 0.0,
                total_days: 0,
                active_days: 0,
                average_per_day: 0.0,
                max_cost_in_single_day: 0.0,
                clients: vec![],
                models: vec![],
            },
            years: vec![],
            contributions: vec![],
            time_metrics: None,
            unpriced_submission_usage: vec![],
            incomplete_cost_dates: Default::default(),
        }
    }

    fn jsonl_line(ts: &str, model: &str, provider: &str, prompt: i64, generated: i64) -> String {
        format!(
            r#"{{"timestamp":"{ts}","userId":"","userAgent":"test","selectedProfileId":"local","eventName":"tokensGenerated","schema":"0.2.0","model":"{model}","provider":"{provider}","promptTokens":{prompt},"generatedTokens":{generated}}}"#
        )
    }

    fn write_jsonl(dir: &Path, lines: &[String]) {
        let mut body = lines.join("\n");
        body.push('\n');
        std::fs::write(dir.join("0.2.0").join("tokensGenerated.jsonl"), body).unwrap();
    }

    fn create_sqlite(path: &Path, rows: &[(&str, &str, i64, i64, &str)]) {
        let conn = rusqlite::Connection::open(path).unwrap();
        conn.execute_batch(
            "CREATE TABLE tokens_generated (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                model TEXT NOT NULL,
                provider TEXT NOT NULL,
                tokens_generated INTEGER NOT NULL,
                tokens_prompt INTEGER NOT NULL DEFAULT 0,
                timestamp DATETIME DEFAULT CURRENT_TIMESTAMP
            );",
        )
        .unwrap();
        for (model, provider, generated, prompt, ts) in rows {
            conn.execute(
                "INSERT INTO tokens_generated (model, provider, tokens_generated, tokens_prompt, timestamp) \
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                rusqlite::params![model, provider, generated, prompt, ts],
            )
            .unwrap();
        }
    }

    const FLASH: &str = "deepseek-v4-flash";
    const DEEPSEEK: &str = "deepseek";
    const MERCURY: &str = "continuedev/default-config/inception/mercury-coder";
    const INCEPTION: &str = "inception";

    #[test]
    fn overlap_dedups_across_formats_and_keeps_sqlite_only_history() {
        let dir = temp_dev_data("dedup");
        // Two JSONL requests, one of which the sqlite store also records.
        write_jsonl(
            &dir,
            &[
                jsonl_line("2026-04-30T10:42:19.810Z", FLASH, DEEPSEEK, 4112, 2655),
                jsonl_line("2026-05-09T15:09:34.552Z", MERCURY, INCEPTION, 7999, 0),
            ],
        );
        // sqlite: duplicate of both JSONL rows plus one pre-JSONL row that
        // exists nowhere else — the merge must keep exactly three events.
        create_sqlite(
            &dir.join("devdata.sqlite"),
            &[
                (FLASH, DEEPSEEK, 2655, 4112, "2026-04-30 10:42:19"),
                (MERCURY, INCEPTION, 0, 7999, "2026-05-09 15:09:34"),
                ("deepseek-v4-pro", DEEPSEEK, 300, 5000, "2026-04-29 09:00:00"),
            ],
        );
        let mut g = graph();
        assert!(apply_from(&dir, &mut g, None));
        let mut days = g.contributions.iter();
        // BTreeMap ordering: 2026-04-29 (sqlite-only), 2026-04-30, 2026-05-09.
        let pre_jsonl = days.next().unwrap();
        assert_eq!(pre_jsonl.date, "2026-04-29");
        assert_eq!(pre_jsonl.totals.tokens, 5300, "sqlite-only history survives");
        let overlap = days.next().unwrap();
        assert_eq!(overlap.date, "2026-04-30");
        assert_eq!(overlap.totals.tokens, 6767, "double-written row counted once");
        assert_eq!(overlap.clients[0].model_id, FLASH);
        assert_eq!(overlap.clients[0].provider_id, DEEPSEEK);
        assert_eq!(overlap.clients[0].messages, 1);
        let last = days.next().unwrap();
        assert_eq!(last.date, "2026-05-09");
        assert_eq!(last.totals.tokens, 7999, "zero-output row counts its prompt");
        assert_eq!(last.clients[0].model_id, MERCURY);
        assert_eq!(last.clients[0].provider_id, INCEPTION);
        assert!(days.next().is_none());
        // Day totals close over their client rows (hard rule 1).
        for day in &g.contributions {
            let rows: i64 = day.clients.iter().map(|cc| cc.tokens.input + cc.tokens.output).sum();
            assert_eq!(day.totals.tokens, rows);
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn day_bucketing_follows_injected_timezone() {
        // 16:53Z is 00:53 next day at UTC+8 but mid-afternoon at UTC-5.
        let events = vec![event_at("2026-04-30T16:53:31.481Z", FLASH, DEEPSEEK, 100, 5)];
        let east = group_by_day_in(&events, None, &tz_plus_8());
        assert_eq!(east[0].date, "2026-05-01");
        let west = group_by_day_in(&events, None, &FixedOffset::west_opt(5 * 3600).unwrap());
        assert_eq!(west[0].date, "2026-04-30");
    }

    fn event_at(ts: &str, model: &str, provider: &str, prompt: i64, generated: i64) -> Event {
        Event {
            at: DateTime::parse_from_rfc3339(ts).unwrap().with_timezone(&Utc),
            model: model.to_string(),
            provider: provider.to_string(),
            prompt,
            generated,
        }
    }

    #[test]
    fn malformed_jsonl_lines_are_skipped_not_fatal() {
        let dir = temp_dev_data("malformed");
        write_jsonl(
            &dir,
            &[
                "not json at all".to_string(),
                jsonl_line("2026-04-30T10:42:19.810Z", FLASH, DEEPSEEK, 4112, 2655),
                r#"{"timestamp":"nope","model":"x"}"#.to_string(),
            ],
        );
        let mut g = graph();
        assert!(apply_from(&dir, &mut g, None));
        assert_eq!(g.contributions.len(), 1);
        assert_eq!(g.contributions[0].totals.tokens, 6767);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn jsonl_only_machine_gets_all_events() {
        let dir = temp_dev_data("jsonl-only");
        write_jsonl(
            &dir,
            &[
                jsonl_line("2026-04-30T10:42:19.810Z", FLASH, DEEPSEEK, 4112, 2655),
                jsonl_line("2026-04-30T15:21:03.430Z", FLASH, DEEPSEEK, 34786, 1896),
            ],
        );
        let mut g = graph();
        assert!(apply_from(&dir, &mut g, None));
        assert_eq!(g.contributions.len(), 1, "same local day collapses to one row");
        assert_eq!(g.contributions[0].totals.tokens, 4112 + 2655 + 34786 + 1896);
        assert_eq!(g.contributions[0].totals.messages, 2);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn missing_dev_data_is_silent_false() {
        let dir = std::env::temp_dir().join(format!(
            "tokenmon-continue-test-absent-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let mut g = graph();
        assert!(!apply_from(&dir, &mut g, None));
        assert!(g.contributions.is_empty());
    }

    #[test]
    fn clients_filter_can_exclude_continue() {
        let mut g = graph();
        let filter = vec!["codex".to_string()];
        assert!(!apply(&mut g, None, Some(&filter)));
        assert!(g.contributions.is_empty());
    }

    #[test]
    fn priced_models_cost_from_pricing_table() {
        let events = vec![event_at("2026-04-30T10:42:19.810Z", FLASH, DEEPSEEK, 1_000_000, 0)];
        let prices: HashMap<String, ModelPrice> = [(
            FLASH.to_string(),
            ModelPrice {
                input_cost_per_million_tokens: Some(2.0),
                output_cost_per_million_tokens: Some(12.0),
                ..Default::default()
            },
        )]
        .into_iter()
        .collect();
        let day = &group_by_day_in(&events, Some(&prices), &tz_plus_8())[0];
        assert!((day.totals.cost - 2.0).abs() < 1e-9, "1M input × $2/M");
        assert!((day.clients[0].cost - 2.0).abs() < 1e-9);
    }

    #[test]
    fn unpriced_models_cost_zero() {
        let events = vec![event_at("2026-04-30T10:42:19.810Z", FLASH, DEEPSEEK, 4112, 2655)];
        let day = &group_by_day_in(&events, None, &tz_plus_8())[0];
        assert_eq!(day.totals.cost, 0.0);
    }
}
