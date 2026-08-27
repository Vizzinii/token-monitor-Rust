//! Static Trae local-DB snapshot merge.
//!
//! Trae's cloud usage API under-reports agentic sessions by ~6x: each of the
//! 33 sessions it recorded carries only a single request's token counts, so
//! the synced `trae-cache` totals are far below what the model actually
//! consumed. The authoritative per-request numbers live in Trae's encrypted
//! local `ai-agent` database (`%APPDATA%\Trae\ModularData\ai-agent\
//! database.db`, SQLCipher). That database was decrypted once — the key is a
//! fixed global constant, not per-installation — and the per-day totals were
//! baked into a static `trae-local.json` snapshot in the data dir.
//!
//! This module reads that snapshot and, when present, replaces the
//! tokscale-parsed `trae` contributions with the snapshot's authoritative day
//! totals. Trae is no longer in use, so a static snapshot is sufficient and no
//! live decryption is attempted at scan time.

use std::collections::HashMap;
use std::path::Path;

use tokscale_core::{ClientContribution, DailyContribution, DailyTotals, GraphResult, TokenBreakdown};

/// Snapshot file name inside the data dir.
pub const SNAPSHOT_FILE: &str = "trae-local.json";
/// Client id the snapshot contributes under — matches tokscale's Trae client.
pub const CLIENT: &str = "trae";

#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    #[serde(default)]
    pub schema_version: i64,
    #[serde(default)]
    pub client: String,
    #[serde(default)]
    pub days: Vec<SnapshotDay>,
}

#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotDay {
    pub date: String,
    #[serde(default)]
    pub tokens: i64,
    #[serde(default)]
    pub input: i64,
    #[serde(default)]
    pub output: i64,
    #[serde(default)]
    pub messages: i64,
    #[serde(default)]
    pub models: HashMap<String, SnapshotModel>,
}

#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotModel {
    #[serde(default)]
    pub tokens: i64,
    #[serde(default)]
    pub input: i64,
    #[serde(default)]
    pub output: i64,
    #[serde(default)]
    pub messages: i64,
}

/// Reads `<data_dir>/trae-local.json`. Missing or unreadable files yield `None`
/// so collection keeps using tokscale's own (under-counted) Trae numbers.
pub fn load(data_dir: &Path) -> Option<Snapshot> {
    let text = std::fs::read_to_string(data_dir.join(SNAPSHOT_FILE)).ok()?;
    match serde_json::from_str(&text) {
        Ok(snapshot) => Some(snapshot),
        Err(err) => {
            eprintln!("[tokenmon] {SNAPSHOT_FILE} parse failed, ignoring: {err}");
            None
        }
    }
}

/// Applies the snapshot in place: drops every tokscale-parsed `trae`
/// contribution (the under-counted API sync data) and appends one
/// contribution per snapshot day. The snapshot stores tokens only; costs are
/// computed here from the same `model-pricing.json` the user edits, so a price
/// change shows up without re-extracting the database. Returns true when
/// applied.
pub fn apply(
    graph: &mut GraphResult,
    data_dir: &Path,
    prices: Option<&std::collections::HashMap<String, crate::pricing::ModelPrice>>,
) -> bool {
    let Some(snapshot) = load(data_dir) else {
        return false;
    };
    if snapshot.days.is_empty() || snapshot.client != CLIENT {
        return false;
    }
    graph.contributions.retain(|c| !is_trae(c));
    for day in &snapshot.days {
        graph.contributions.push(contribution(day, prices));
    }
    true
}

fn is_trae(c: &DailyContribution) -> bool {
    c.clients.iter().any(|cc| cc.client == CLIENT)
}

/// Cost for one model's day totals, in USD: input/output per million tokens
/// from the same pricing file the rest of the counter uses (base tier only —
/// the snapshot has no cache/reasoning split). Unknown models cost nothing.
fn model_cost(
    model: &str,
    input: i64,
    output: i64,
    prices: Option<&std::collections::HashMap<String, crate::pricing::ModelPrice>>,
) -> f64 {
    let Some(price) = prices.and_then(|p| p.get(model)) else {
        return 0.0;
    };
    let input_per_m = price.input_cost_per_million_tokens.unwrap_or(0.0);
    let output_per_m = price.output_cost_per_million_tokens.unwrap_or(0.0);
    input.max(0) as f64 / 1e6 * input_per_m + output.max(0) as f64 / 1e6 * output_per_m
}

/// Builds one day's contribution. The day-level totals are authoritative; the
/// per-model rows sum to the same input/output so the models map closes over
/// the day total (hard rule 1), and the day cost closes over the model costs.
fn contribution(
    day: &SnapshotDay,
    prices: Option<&std::collections::HashMap<String, crate::pricing::ModelPrice>>,
) -> DailyContribution {
    let breakdown = TokenBreakdown {
        input: day.input.max(0),
        output: day.output.max(0),
        cache_read: 0,
        cache_write: 0,
        reasoning: 0,
    };
    let tokens = if day.tokens > 0 {
        day.tokens
    } else {
        breakdown.input + breakdown.output
    };
    let (clients, cost) = if day.models.is_empty() {
        (
            vec![ClientContribution {
                client: CLIENT.to_string(),
                model_id: "trae-local".to_string(),
                provider_id: String::new(),
                tokens: breakdown.clone(),
                cost: 0.0,
                messages: day.messages.max(0) as i32,
            }],
            0.0,
        )
    } else {
        let mut clients = Vec::with_capacity(day.models.len());
        let mut cost = 0.0;
        for (model, m) in &day.models {
            let model_cost = model_cost(model, m.input, m.output, prices);
            cost += model_cost;
            clients.push(ClientContribution {
                client: CLIENT.to_string(),
                model_id: model.clone(),
                provider_id: String::new(),
                tokens: TokenBreakdown {
                    input: m.input.max(0),
                    output: m.output.max(0),
                    cache_read: 0,
                    cache_write: 0,
                    reasoning: 0,
                },
                cost: model_cost,
                messages: m.messages.max(0) as i32,
            });
        }
        (clients, cost)
    };
    DailyContribution {
        date: day.date.clone(),
        totals: DailyTotals {
            tokens,
            cost,
            messages: day.messages.max(0) as i32,
        },
        intensity: 0,
        token_breakdown: breakdown,
        clients,
        active_time_ms: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn graph_with(contributions: Vec<DailyContribution>) -> GraphResult {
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
            contributions,
            time_metrics: None,
            unpriced_submission_exclusions: vec![],
        }
    }

    fn trae_contribution(date: &str, tokens: i64) -> DailyContribution {
        DailyContribution {
            date: date.to_string(),
            totals: DailyTotals {
                tokens,
                cost: 0.0,
                messages: 1,
            },
            intensity: 0,
            token_breakdown: TokenBreakdown {
                input: tokens,
                output: 0,
                cache_read: 0,
                cache_write: 0,
                reasoning: 0,
            },
            clients: vec![ClientContribution {
                client: "trae".to_string(),
                model_id: "gemini-3-pro-preview".to_string(),
                provider_id: String::new(),
                tokens: TokenBreakdown {
                    input: tokens,
                    output: 0,
                    cache_read: 0,
                    cache_write: 0,
                    reasoning: 0,
                },
                cost: 0.0,
                messages: 1,
            }],
            active_time_ms: None,
        }
    }

    const SNAPSHOT: &str = r#"{
        "schemaVersion": 1,
        "client": "trae",
        "days": [
            {
                "date": "2026-02-14",
                "tokens": 2673525,
                "input": 2600000,
                "output": 73525,
                "messages": 100,
                "models": {
                    "gemini-3-pro-preview": { "tokens": 2673525, "input": 2600000, "output": 73525, "messages": 100 }
                }
            }
        ]
    }"#;

    #[test]
    fn load_parses_generated_snapshot_file() {
        let dir = std::env::temp_dir().join("trae-local-test-load");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(SNAPSHOT_FILE), SNAPSHOT).unwrap();
        let snap = load(&dir).expect("snapshot loads");
        assert_eq!(snap.days.len(), 1);
        assert_eq!(snap.days[0].date, "2026-02-14");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn missing_snapshot_yields_none() {
        let dir = std::env::temp_dir().join("trae-local-test-missing");
        std::fs::create_dir_all(&dir).unwrap();
        assert!(load(&dir).is_none());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn apply_replaces_trae_contributions() {
        let dir = std::env::temp_dir().join("trae-local-test-apply");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(SNAPSHOT_FILE), SNAPSHOT).unwrap();
        let mut graph = graph_with(vec![
            trae_contribution("2026-02-14", 1_896_156), // under-counted API sync data
            trae_contribution("2026-02-14", 100), // second sync artifact
        ]);
        assert!(apply(&mut graph, &dir, None));
        let trae_days: Vec<&DailyContribution> = graph
            .contributions
            .iter()
            .filter(|c| c.clients.iter().any(|cc| cc.client == "trae"))
            .collect();
        assert_eq!(trae_days.len(), 1, "old trae contributions removed, one snapshot day kept");
        assert_eq!(trae_days[0].totals.tokens, 2_673_525);
        assert_eq!(trae_days[0].clients[0].model_id, "gemini-3-pro-preview");
        assert_eq!(trae_days[0].totals.cost, 0.0, "no pricing table supplied");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn snapshot_models_are_priced_from_pricing_file() {
        let dir = std::env::temp_dir().join("trae-local-test-price");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(SNAPSHOT_FILE), SNAPSHOT).unwrap();
        let prices: std::collections::HashMap<String, crate::pricing::ModelPrice> = [(
            "gemini-3-pro-preview".to_string(),
            crate::pricing::ModelPrice {
                input_cost_per_million_tokens: Some(2.0),
                output_cost_per_million_tokens: Some(12.0),
                ..Default::default()
            },
        )]
        .into_iter()
        .collect();
        let mut graph = graph_with(vec![]);
        assert!(apply(&mut graph, &dir, Some(&prices)));
        let day = &graph.contributions[0];
        // input 2,600,000 × $2/M + output 73,525 × $12/M
        let expected = 2.6 * 2.0 + 73_525.0 / 1e6 * 12.0;
        assert!((day.totals.cost - expected).abs() < 1e-6, "day cost closes over model cost: {} vs {}", day.totals.cost, expected);
        assert!((day.clients[0].cost - expected).abs() < 1e-6);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn apply_noop_without_snapshot() {
        let dir = std::env::temp_dir().join("trae-local-test-noop");
        std::fs::create_dir_all(&dir).unwrap();
        let mut graph = graph_with(vec![trae_contribution("2026-02-14", 500)]);
        assert!(!apply(&mut graph, &dir, None));
        assert_eq!(graph.contributions.len(), 1);
        std::fs::remove_dir_all(&dir).ok();
    }
}