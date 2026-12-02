//! Live Antigravity transcript merge — the third documented local-parse
//! exception after `trae_local` and `continue_local` (see PLAN.md).
//!
//! tokscale-core already reads Antigravity's *sync cache* under
//! `antigravity-cache/sessions/*.jsonl`, but that cache only exists after a
//! separate `tokscale antigravity sync` step. The running client also keeps a
//! plain JSONL transcript of every model response under
//! `<home>/.gemini/antigravity*/brain/<session-id>/.system_generated/logs/transcript.jsonl`.
//! Those rows carry authoritative per-call usage as `input_tokens`,
//! `output_tokens` and `cache_read_tokens`, together with `created_at` and
//! `model`. This module reads that live source directly.
//!
//! Deliberate exclusions:
//! * `transcript_full.jsonl` holds the same usage rows with different quoting
//!   of tool arguments — reading both would double-count.
//! * `logs/chunks/**/*.jsonl` are partial copies of the same rows.
//!
//! If a non-empty tokscale sync cache is present, this module stands down so
//! the core source stays authoritative and no client is counted twice.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::BufRead;
use std::path::{Path, PathBuf};

use chrono::{DateTime, TimeZone, Utc};
use serde_json::Value;
use tokscale_core::{
    ClientContribution, DailyContribution, DailyTotals, GraphResult, TokenBreakdown,
};

use crate::config;
use crate::pricing::{self, ModelPrice};

/// Client id the merged rows contribute under — matches tokscale's id.
pub const CLIENT: &str = "antigravity";

/// Session roots enumerated by the upstream sync command.
const SESSION_ROOTS: [&str; 3] = ["antigravity-ide", "antigravity", "antigravity-backup"];
/// The one file per session that carries usage. See module docs for exclusions.
const TRANSCRIPT_REL: &str = ".system_generated/logs/transcript.jsonl";

#[derive(Debug, Clone)]
struct Event {
    at: DateTime<Utc>,
    dedup_key: String,
    model: String,
    input: i64,
    output: i64,
    cache_read: i64,
    cache_write: i64,
    reasoning: i64,
}

/// Merges live transcript usage into the graph as `antigravity` contributions.
/// Honors an explicit `--clients` filter. Returns true when days were appended;
/// a machine without transcript files is the normal false path and stays quiet.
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
    if synced_cache_present() {
        eprintln!(
            "[tokenmon] antigravity: tokscale sync cache present, skipping live transcripts"
        );
        return false;
    }
    apply_from_home(&config::home_root_dir(), graph, prices)
}

/// True when tokscale's own Antigravity source has usable artifacts. Resolved
/// through the same path helper the pinned core uses for its config root.
fn synced_cache_present() -> bool {
    let sessions = tokscale_core::paths::get_config_dir()
        .join("antigravity-cache")
        .join("sessions");
    let Ok(entries) = std::fs::read_dir(sessions) else {
        return false;
    };
    entries.flatten().any(|entry| {
        entry.path().extension().and_then(|ext| ext.to_str()) == Some("jsonl")
    })
}

/// Merge from an injected home directory, so tests can build a temp tree.
fn apply_from_home(
    home: &Path,
    graph: &mut GraphResult,
    prices: Option<&HashMap<String, ModelPrice>>,
) -> bool {
    let sessions = collect_sessions(home);
    let mut events = Vec::new();
    let mut seen = HashSet::new();
    let mut bad = 0;
    for (session, path) in &sessions {
        bad += read_transcript(session, path, &mut events, &mut seen);
    }
    if events.is_empty() {
        return false;
    }
    let days = group_by_day(&events, prices);
    let tokens: i64 = days.iter().map(|day| day.totals.tokens).sum();
    eprintln!(
        "[tokenmon] antigravity: merged {} unique responses from {} session(s) into {} day(s), {tokens} tokens",
        events.len(),
        sessions.len(),
        days.len()
    );
    if bad > 0 {
        eprintln!("[tokenmon] antigravity: skipped {bad} malformed line(s)");
    }
    graph.contributions.extend(days);
    true
}

/// One transcript per session directory. Session ids come from the directory
/// name, exactly as the upstream sync code does for its filesystem candidates.
fn collect_sessions(home: &Path) -> Vec<(String, PathBuf)> {
    let mut sessions = Vec::new();
    for root in SESSION_ROOTS {
        let brain = home.join(".gemini").join(root).join("brain");
        let Ok(entries) = std::fs::read_dir(brain) else {
            continue;
        };
        for entry in entries.flatten() {
            if !entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                continue;
            }
            let path = entry.path().join(TRANSCRIPT_REL);
            if path.is_file() {
                sessions.push((entry.file_name().to_string_lossy().into_owned(), path));
            }
        }
    }
    sessions.sort_by(|a, b| a.0.cmp(&b.0));
    sessions
}

/// Reads one transcript. Malformed or non-usage lines are skipped, never fatal.
/// Returns the number of skipped lines.
fn read_transcript(
    session: &str,
    path: &Path,
    out: &mut Vec<Event>,
    seen: &mut HashSet<String>,
) -> usize {
    let Ok(file) = std::fs::File::open(path) else {
        return 0;
    };
    let mut bad = 0;
    for line in std::io::BufReader::new(file).lines() {
        let Ok(line) = line else {
            bad += 1;
            continue;
        };
        if line.trim().is_empty() {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(&line) else {
            bad += 1;
            continue;
        };
        let Some(event) = parse_event(session, &value) else {
            continue;
        };
        if seen.insert(event.dedup_key.clone()) {
            out.push(event);
        }
    }
    bad
}

fn parse_event(session: &str, value: &Value) -> Option<Event> {
    let at = parse_time(value.get("created_at"))?;
    let model = value
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or("unknown")
        .trim()
        .to_string();
    let input = to_i64(value.get("input_tokens"));
    let output = to_i64(value.get("output_tokens"));
    let cache_read = to_i64(value.get("cache_read_tokens"));
    let cache_write = to_i64(value.get("cache_write_tokens"));
    let reasoning = to_i64(value.get("reasoning_tokens"));
    if input == 0 && output == 0 && cache_read == 0 && cache_write == 0 && reasoning == 0 {
        return None;
    }
    let dedup_key = match value.get("step_index").and_then(Value::as_i64) {
        Some(step) => format!("{session}|step={step}"),
        None => format!(
            "{session}|ts={}|{model}|{input}|{output}|{cache_read}|{cache_write}|{reasoning}",
            at.timestamp()
        ),
    };
    Some(Event {
        at,
        dedup_key,
        model,
        input,
        output,
        cache_read,
        cache_write,
        reasoning,
    })
}

fn parse_time(value: Option<&Value>) -> Option<DateTime<Utc>> {
    match value {
        Some(Value::String(text)) => DateTime::parse_from_rfc3339(text)
            .ok()
            .map(|at| at.with_timezone(&Utc)),
        Some(Value::Number(number)) => {
            let raw = number.as_i64()?;
            let seconds = if raw.abs() > 10_000_000_000_000 {
                raw / 1000
            } else {
                raw
            };
            Utc.timestamp_opt(seconds, 0).single()
        }
        _ => None,
    }
}

fn to_i64(value: Option<&Value>) -> i64 {
    let parsed = match value {
        Some(Value::Number(number)) => number
            .as_i64()
            .or_else(|| number.as_u64().and_then(|n| i64::try_from(n).ok()))
            .unwrap_or(0),
        Some(Value::String(text)) => text.trim().parse().unwrap_or(0),
        _ => 0,
    };
    parsed.max(0)
}

/// Aggregates events into one contribution per local calendar day and model.
/// Day totals close over their client rows (hard rule 1).
fn group_by_day(
    events: &[Event],
    prices: Option<&HashMap<String, ModelPrice>>,
) -> Vec<DailyContribution> {
    group_by_day_in(events, prices, &chrono::Local)
}

fn group_by_day_in<T: TimeZone>(
    events: &[Event],
    prices: Option<&HashMap<String, ModelPrice>>,
    tz: &T,
) -> Vec<DailyContribution>
where
    T::Offset: std::fmt::Display,
{
    // (date, model) -> (input, output, cacheRead, cacheWrite, reasoning, messages)
    let mut cells: BTreeMap<(String, String), (i64, i64, i64, i64, i64, i32)> = BTreeMap::new();
    for event in events {
        let date = event.at.with_timezone(tz).format("%Y-%m-%d").to_string();
        let cell = cells.entry((date, event.model.clone())).or_default();
        cell.0 += event.input.max(0);
        cell.1 += event.output.max(0);
        cell.2 += event.cache_read.max(0);
        cell.3 += event.cache_write.max(0);
        cell.4 += event.reasoning.max(0);
        cell.5 += 1;
    }
    let mut days: BTreeMap<String, Vec<ClientContribution>> = BTreeMap::new();
    for ((date, model), (input, output, cache_read, cache_write, reasoning, messages)) in cells {
        // Bucket-aware pricing: these rows carry a real cache split, so the
        // input/output-only helper would drop the cached share of the bill.
        let cost = pricing::bucket_cost(&model, input, output, cache_read, prices);
        days.entry(date).or_default().push(ClientContribution {
            client: CLIENT.to_string(),
            model_id: model,
            provider_id: String::new(),
            tokens: TokenBreakdown {
                input,
                output,
                cache_read,
                cache_write,
                reasoning,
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
            let mut cost = 0.0;
            let mut messages = 0;
            for cc in &clients {
                breakdown.input += cc.tokens.input;
                breakdown.output += cc.tokens.output;
                breakdown.cache_read += cc.tokens.cache_read;
                breakdown.cache_write += cc.tokens.cache_write;
                breakdown.reasoning += cc.tokens.reasoning;
                cost += cc.cost;
                messages += cc.messages;
            }
            let tokens = breakdown.input
                + breakdown.output
                + breakdown.cache_read
                + breakdown.cache_write
                + breakdown.reasoning;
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
    use std::sync::atomic::{AtomicUsize, Ordering};

    static TEST_ID: AtomicUsize = AtomicUsize::new(0);

    fn empty_graph() -> GraphResult {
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

    fn write_transcript(home: &Path, root: &str, session: &str, lines: &[&str]) {
        let dir = home
            .join(".gemini")
            .join(root)
            .join("brain")
            .join(session)
            .join(".system_generated")
            .join("logs");
        std::fs::create_dir_all(&dir).expect("create transcript dir");
        let body = format!("{}\n", lines.join("\n"));
        std::fs::write(dir.join("transcript.jsonl"), body).expect("write transcript");
    }

    fn temp_home() -> PathBuf {
        let id = TEST_ID.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "tokenmon-antigravity-test-{}-{}",
            std::process::id(),
            id
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("create temp home");
        path
    }

    const USAGE: &str = r#"{"step_index":7,"source":"MODEL","type":"PLANNER_RESPONSE","status":"DONE","created_at":"2026-11-30T06:52:55Z","model":"gemini-4-neon-high","input_tokens":1000000,"output_tokens":100000,"cache_read_tokens":50000}"#;

    #[test]
    fn missing_transcripts_are_silent() {
        let home = temp_home();
        let mut graph = empty_graph();
        assert!(!apply_from_home(&home, &mut graph, None));
        assert!(graph.contributions.is_empty());
        std::fs::remove_dir_all(&home).ok();
    }

    #[test]
    fn duplicate_session_step_is_counted_once_across_roots() {
        let home = temp_home();
        write_transcript(&home, "antigravity", "sess-A", &[USAGE]);
        write_transcript(&home, "antigravity-backup", "sess-A", &[USAGE]);
        let mut graph = empty_graph();
        assert!(apply_from_home(&home, &mut graph, None));
        assert_eq!(graph.contributions.len(), 1);
        assert_eq!(graph.contributions[0].totals.tokens, 1_150_000);
        assert_eq!(graph.contributions[0].clients.len(), 1);
        std::fs::remove_dir_all(&home).ok();
    }

    #[test]
    fn day_bucketing_uses_injected_timezone_and_prices_close() {
        let row = r#"{"step_index":1,"created_at":"2026-11-30T23:30:00Z","model":"m","input_tokens":1000000,"output_tokens":100000,"cache_read_tokens":50000}"#;
        let value: Value = serde_json::from_str(row).unwrap();
        let event = parse_event("sess-B", &value).unwrap();
        let mut prices = HashMap::new();
        prices.insert(
            "m".to_string(),
            ModelPrice {
                input_cost_per_million_tokens: Some(1.0),
                output_cost_per_million_tokens: Some(2.0),
                ..Default::default()
            },
        );
        let offset = FixedOffset::east_opt(8 * 3600).unwrap();
        let days = group_by_day_in(&[event], Some(&prices), &offset);
        assert_eq!(days.len(), 1);
        assert_eq!(days[0].date, "2026-12-01");
        assert_eq!(days[0].totals.tokens, 1_150_000);
        assert!((days[0].totals.cost - 1.2).abs() < 1e-9);
        let client_tokens: i64 = days[0]
            .clients
            .iter()
            .flat_map(|cc| {
                [
                    cc.tokens.input,
                    cc.tokens.output,
                    cc.tokens.cache_read,
                    cc.tokens.cache_write,
                    cc.tokens.reasoning,
                ]
            })
            .sum();
        assert_eq!(client_tokens, days[0].totals.tokens);
    }

    #[test]
    fn cache_read_tokens_are_priced_not_dropped() {
        // Live transcripts report a large cached share; pricing only
        // input/output would under-report the bill on every cached turn.
        let row = r#"{"step_index":2,"created_at":"2026-11-30T06:52:55Z","model":"m","input_tokens":1000000,"output_tokens":0,"cache_read_tokens":2000000}"#;
        let value: Value = serde_json::from_str(row).unwrap();
        let event = parse_event("sess-C", &value).unwrap();
        let mut prices = HashMap::new();
        prices.insert(
            "m".to_string(),
            ModelPrice {
                input_cost_per_million_tokens: Some(3.0),
                output_cost_per_million_tokens: Some(15.0),
                cache_read_input_token_cost_per_million_tokens: Some(0.15),
                ..Default::default()
            },
        );
        let offset = FixedOffset::east_opt(8 * 3600).unwrap();
        let days = group_by_day_in(&[event], Some(&prices), &offset);
        // 1M input × $3/M + 2M cache read × $0.15/M = $3.30
        assert!((days[0].totals.cost - 3.3).abs() < 1e-9, "day cost {}", days[0].totals.cost);
        assert!(
            (days[0].clients[0].cost - 3.3).abs() < 1e-9,
            "client row must carry the same cost"
        );
    }

    #[test]
    fn clients_filter_excludes_this_source() {
        let mut graph = empty_graph();
        let filter = vec!["continue".to_string()];
        assert!(!apply(&mut graph, None, Some(&filter)));
        assert!(graph.contributions.is_empty());
    }
}
