//! Collection: one `generate_local_graph_report` full scan, bucketed into
//! today/month/allTime windows and stamped into a `DeviceRecord`.

use chrono::{DateTime, Local};
use tokscale_core::{
    generate_local_graph_report, ClientContribution, DailyContribution, GraphResult, GroupBy,
    ReportOptions, WorktreeRollup,
};

use crate::antigravity_local;
use crate::config::Config;
use crate::continue_local;
use crate::pricing;
use crate::record::{
    self, compute_period_windows, DayTotal, DeviceRecord, Period, SCHEMA_VERSION,
};
use crate::trae_local;

use std::collections::BTreeMap;

/// One full scan for this device. Takes `now` once up front and threads it
/// through bucketing and the period windows so a local midnight cannot split
/// the pass (hard rule 5). Custom model pricing is synced into tokscale's
/// pricing file first; a failed sync only warns — collection and the last
/// known prices still stand (same philosophy as the netdisk mirror).
pub async fn collect_device_record(cfg: &Config) -> Result<DeviceRecord, String> {
    let now = Local::now();
    if let Err(err) = pricing::sync_to_tokscale(cfg) {
        eprintln!("[tokenmon] custom pricing sync failed, scanning with previous prices: {err}");
    }
    let options = ReportOptions {
        home_dir: None,
        use_env_roots: true,
        clients: cfg.clients.clone(),
        since: Some(cfg.all_time_since.clone()),
        until: None,
        year: None,
        group_by: GroupBy::ClientModel,
        worktree_rollup: WorktreeRollup::default(),
        scanner_settings: Default::default(),
    };
    let mut graph = generate_local_graph_report(options).await?;
    // Trae's cloud usage API keeps only single-request counts per session
    // (~6x under-count); when a trae-local.json snapshot exists it carries the
    // authoritative per-day totals and replaces the synced contributions. The
    // snapshot stores tokens only — model costs come from the same
    // model-pricing.json file the user edits (read fresh each scan, so price
    // edits apply to Trae rows too).
    let trae_prices = pricing::active_model_pricing_path(cfg.netdisk_dir.as_deref())
        .and_then(|path| std::fs::read_to_string(path).ok())
        .and_then(|text| serde_json::from_str::<crate::pricing::ModelPricingFile>(&text).ok())
        .map(|file| file.models.into_iter().collect());
    if trae_local::apply(&mut graph, &cfg.data_dir, trae_prices.as_ref()) {
        eprintln!("[tokenmon] trae contributions replaced by local snapshot");
    }
    // Continue (VS Code extension) keeps its own per-request usage log under
    // ~/.continue/dev_data; tokscale has no Continue source, so merge it here
    // (second documented local-parse exception — see continue_local.rs).
    continue_local::apply(&mut graph, trae_prices.as_ref(), cfg.clients.as_deref());
    // Antigravity also writes a plain JSONL transcript of live model
    // responses under the session brain dirs. tokscale-core only reads the
    // sync-cache copy, so merge the live source here — but stand down if the
    // sync cache exists, to avoid counting the same client twice.
    antigravity_local::apply(&mut graph, trae_prices.as_ref(), cfg.clients.as_deref());
    Ok(build_record(&graph, now, cfg))
}

/// Buckets daily contributions into the three windows and composes the wire
/// record. Pure and deterministic given the inputs, so tests can drive it
/// with synthetic contributions.
pub fn build_record(graph: &GraphResult, now: DateTime<Local>, cfg: &Config) -> DeviceRecord {
    let (today, month, all_time, daily) = bucket_contributions(
        &graph.contributions,
        now,
        &cfg.all_time_since,
    );
    let windows = compute_period_windows(now);
    DeviceRecord {
        schema_version: SCHEMA_VERSION,
        device_id: format!(
            "{}-{}",
            record::device_id_from_hostname(&cfg.hostname),
            cfg.fingerprint
        ),
        hostname: cfg.hostname.clone(),
        platform: cfg.platform.clone(),
        updated_at: now
            .with_timezone(&chrono::Utc)
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        period_windows: windows,
        today,
        month,
        all_time,
        daily,
    }
}

/// Splits contributions into today / this month / all-time windows plus the
/// per-day trend series. `date` is the local calendar day the producing scan
/// bucketed each contribution into; the comparisons are lexical (fixed-width
/// keys).
pub fn bucket_contributions(
    contributions: &[DailyContribution],
    now: DateTime<Local>,
    all_time_since: &str,
) -> (Period, Period, Period, BTreeMap<String, DayTotal>) {
    let today_key = now.format("%Y-%m-%d").to_string();
    let month_key = now.format("%Y-%m").to_string();

    let mut today = Period::default();
    let mut month = Period::default();
    let mut all_time = Period::default();
    let mut daily: BTreeMap<String, DayTotal> = BTreeMap::new();

    for c in contributions {
        // The core scan already honors `since`; this guard is defense in
        // depth so an out-of-range row can never leak into allTime.
        if c.date.as_str() < all_time_since {
            continue;
        }
        add_contribution(&mut all_time, c);
        if c.date.starts_with(&month_key) {
            add_contribution(&mut month, c);
        }
        if c.date == today_key {
            add_contribution(&mut today, c);
        }
        // Trend series covers the same window as allTime (same since-guard);
        // plan A rebuilds the whole map from every scan. The v4 per-day
        // breakdown rides along so the by-model/by-client tables can filter
        // to one day.
        let day = daily.entry(c.date.clone()).or_default();
        day.tokens += c.totals.tokens;
        day.cost += c.totals.cost;
        add_key_breakdown(&mut day.clients, &mut day.models, &mut day.model_costs, c);
    }

    round_cost(&mut today);
    round_cost(&mut month);
    round_cost(&mut all_time);
    for day in daily.values_mut() {
        day.cost = (day.cost * 1_000_000.0).round() / 1_000_000.0;
        for cost in day.model_costs.values_mut() {
            *cost = (*cost * 1_000_000.0).round() / 1_000_000.0;
        }
    }
    (today, month, all_time, daily)
}

/// Folds one contribution's per-(client, model) rows into the per-key maps
/// shared by windows (`Period`) and single days (`DayTotal`). Per-key maps
/// use the same authoritative notion of "tokens for this key" as the day
/// total, so the maps close over their enclosing total.
fn add_key_breakdown(
    clients: &mut BTreeMap<String, i64>,
    models: &mut BTreeMap<String, i64>,
    model_costs: &mut BTreeMap<String, f64>,
    c: &DailyContribution,
) {
    for cc in &c.clients {
        let tokens = client_tokens(cc);
        if tokens > 0 {
            *clients.entry(cc.client.clone()).or_insert(0) += tokens;
            *models.entry(cc.model_id.clone()).or_insert(0) += tokens;
            *model_costs.entry(cc.model_id.clone()).or_insert(0.0) += cc.cost;
        }
    }
}

/// Adds one day's authoritative totals and breakdown into a period.
fn add_contribution(period: &mut Period, c: &DailyContribution) {
    period.total_tokens += c.totals.tokens;
    period.cost_usd += c.totals.cost;
    period.input += c.token_breakdown.input;
    period.output += c.token_breakdown.output;
    period.cache_read += c.token_breakdown.cache_read;
    period.cache_write += c.token_breakdown.cache_write;
    add_key_breakdown(
        &mut period.clients,
        &mut period.models,
        &mut period.model_costs,
        c,
    );
}

fn client_tokens(cc: &ClientContribution) -> i64 {
    cc.tokens
        .input
        .saturating_add(cc.tokens.output)
        .saturating_add(cc.tokens.cache_read)
        .saturating_add(cc.tokens.cache_write)
        .saturating_add(cc.tokens.reasoning)
}

/// Match the JS aggregate's cost precision so cross-device sums stay stable.
fn round_cost(period: &mut Period) {
    period.cost_usd = (period.cost_usd * 1_000_000.0).round() / 1_000_000.0;
    for cost in period.model_costs.values_mut() {
        *cost = (*cost * 1_000_000.0).round() / 1_000_000.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use tokscale_core::{DailyTotals, TokenBreakdown};

    fn contribution(date: &str, tokens: i64, cost: f64, client: &str, model: &str) -> DailyContribution {
        DailyContribution {
            date: date.to_string(),
            totals: DailyTotals {
                tokens,
                cost,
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
                client: client.to_string(),
                model_id: model.to_string(),
                provider_id: "".to_string(),
                tokens: TokenBreakdown {
                    input: tokens,
                    output: 0,
                    cache_read: 0,
                    cache_write: 0,
                    reasoning: 0,
                },
                cost,
                messages: 1,
            }],
            active_time_ms: None,
        }
    }

    fn now_at(y: i32, m: u32, d: u32) -> DateTime<Local> {
        Local
            .with_ymd_and_hms(y, m, d, 10, 0, 0)
            .earliest()
            .expect("valid local datetime")
    }

    #[test]
    fn buckets_three_windows() {
        let contribs = vec![
            contribution("2026-08-24", 100, 0.01, "codex", "gpt-x"),
            contribution("2026-08-25", 200, 0.02, "codex", "gpt-x"),
            contribution("2026-08-25", 50, 0.005, "claude", "claude-x"),
            contribution("2026-07-31", 500, 0.05, "codex", "gpt-x"),
        ];
        let (today, month, all_time, _) = bucket_contributions(&contribs, now_at(2026, 8, 25), "2024-01-01");
        assert_eq!(today.total_tokens, 250);
        assert_eq!(month.total_tokens, 350);
        assert_eq!(all_time.total_tokens, 850);
        assert_eq!(today.clients.get("claude"), Some(&50));
        assert_eq!(today.models.get("gpt-x"), Some(&200));
    }

    #[test]
    fn daily_series_sums_per_day_and_rounds_cost() {
        let contribs = vec![
            contribution("2026-08-24", 100, 0.01, "codex", "gpt-x"),
            contribution("2026-08-25", 200, 0.02, "codex", "gpt-x"),
            contribution("2026-08-25", 50, 0.005123456789, "claude", "claude-x"),
        ];
        let (_, _, _, daily) = bucket_contributions(&contribs, now_at(2026, 8, 25), "2024-01-01");
        assert_eq!(daily.len(), 2, "one entry per calendar day");
        assert_eq!(daily["2026-08-25"].tokens, 250);
        assert_eq!(daily["2026-08-25"].cost, 0.025123);
        assert_eq!(daily["2026-08-24"].tokens, 100);
    }

    #[test]
    fn daily_series_keeps_per_day_client_model_breakdown() {
        let contribs = vec![
            contribution("2026-08-25", 200, 0.02, "codex", "gpt-x"),
            contribution("2026-08-25", 50, 0.005, "claude", "claude-x"),
            contribution("2026-08-24", 100, 0.01, "codex", "gpt-x"),
        ];
        let (_, _, _, daily) = bucket_contributions(&contribs, now_at(2026, 8, 25), "2024-01-01");
        let day = &daily["2026-08-25"];
        assert_eq!(day.clients.get("codex"), Some(&200));
        assert_eq!(day.clients.get("claude"), Some(&50));
        assert_eq!(day.models.get("gpt-x"), Some(&200));
        assert_eq!(day.models.get("claude-x"), Some(&50));
        assert_eq!(day.model_costs.get("gpt-x"), Some(&0.02));
        assert_eq!(day.model_costs.get("claude-x"), Some(&0.005));
        assert!(
            !daily["2026-08-24"].clients.contains_key("claude"),
            "the breakdown stays scoped to its own day"
        );
    }

    #[test]
    fn daily_series_respects_since_filter() {
        let contribs = vec![contribution("2023-12-31", 100, 0.01, "codex", "gpt-x")];
        let (_, _, _, daily) = bucket_contributions(&contribs, now_at(2026, 8, 25), "2024-01-01");
        assert!(daily.is_empty(), "pre-epoch days never enter the series");
    }

    #[test]
    fn since_filter_keeps_old_rows_out_of_all_time() {
        let contribs = vec![
            contribution("2023-12-31", 100, 0.01, "codex", "gpt-x"),
            contribution("2024-01-01", 200, 0.02, "codex", "gpt-x"),
        ];
        let (_, _, all_time, _) = bucket_contributions(&contribs, now_at(2026, 8, 25), "2024-01-01");
        assert_eq!(all_time.total_tokens, 200);
    }

    #[test]
    fn reasoning_counts_towards_key_totals() {
        // A disjoint-reasoning client (output < reasoning) must still close
        // over total_tokens, which includes reasoning (hard rule 1).
        let mut c = contribution("2026-08-25", 300, 0.03, "zcode", "deepseek");
        c.token_breakdown = TokenBreakdown {
            input: 100,
            output: 50,
            cache_read: 100,
            cache_write: 0,
            reasoning: 50,
        };
        let (today, _, _, _) = bucket_contributions(&[c], now_at(2026, 8, 25), "2024-01-01");
        assert_eq!(today.total_tokens, 300);
        assert_eq!(today.input, 100);
        assert_eq!(today.output, 50);
        assert_eq!(today.clients.get("zcode"), Some(&300));
    }

    #[test]
    fn cost_rounded_to_six_decimals() {
        let c = contribution("2026-08-25", 100, 0.123456789, "codex", "gpt-x");
        let (today, _, _, _) = bucket_contributions(&[c], now_at(2026, 8, 25), "2024-01-01");
        assert_eq!(today.cost_usd, 0.123457);
    }

    #[test]
    fn model_costs_accumulate_per_model_and_round() {
        let mut c = contribution("2026-08-25", 600, 0.123457189, "codex", "gpt-x");
        c.clients = vec![
            ClientContribution {
                client: "codex".to_string(),
                model_id: "gpt-x".to_string(),
                provider_id: String::new(),
                tokens: c.token_breakdown.clone(),
                cost: 0.123456789,
                messages: 1,
            },
            ClientContribution {
                client: "zcode".to_string(),
                model_id: "deepseek-x".to_string(),
                provider_id: String::new(),
                tokens: TokenBreakdown {
                    input: 300,
                    output: 0,
                    cache_read: 0,
                    cache_write: 0,
                    reasoning: 0,
                },
                cost: 0.0000004,
                messages: 1,
            },
        ];
        let (today, _, _, _) = bucket_contributions(&[c], now_at(2026, 8, 25), "2024-01-01");
        assert_eq!(today.model_costs.get("gpt-x"), Some(&0.123457), "six-decimal rounding like costUsd");
        assert_eq!(today.model_costs.get("deepseek-x"), Some(&0.0), "tiny cost rounds to zero");
    }

    #[test]
    fn device_id_composes_hostname_and_fingerprint() {
        let cfg = Config {
            hostname: "DESKTOP-A".to_string(),
            fingerprint: "3f8a2c".to_string(),
            ..Default::default()
        };
        let graph = GraphResult {
            meta: tokscale_core::GraphMeta {
                generated_at: "2026-08-25T02:00:00.000Z".to_string(),
                version: "4.13.0".to_string(),
                date_range_start: "2026-08-25".to_string(),
                date_range_end: "2026-08-25".to_string(),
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
        };
        let rec = build_record(&graph, now_at(2026, 8, 25), &cfg);
        assert_eq!(rec.device_id, "desktop-a-3f8a2c");
        assert_eq!(rec.hostname, "DESKTOP-A");
        assert_eq!(rec.period_windows.today.key, "2026-08-25");
    }
}
