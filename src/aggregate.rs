//! Multi-device aggregation: sums the non-expired windows of every deduped
//! device record into fleet totals and builds the per-host rows the TUI
//! renders. Semantics ported from `src/shared/usage.js` `aggregateDevices`:
//! today/month drop out once their window ended, allTime never expires.

use crate::record::{add_period_into, is_period_expired, DayTotal, DeviceRecord, Period};

use std::collections::BTreeMap;

#[derive(Debug, Clone, Default)]
pub struct FleetPeriods {
    pub today: Period,
    pub month: Period,
    pub all_time: Period,
}

/// One host's row for the TUI. `today_expired`/`month_expired` mark windows
/// whose `endsAt` has passed: their tokens are excluded from the fleet totals
/// and the row renders grayed out.
#[derive(Debug, Clone)]
pub struct DeviceRow {
    pub device_id: String,
    pub hostname: String,
    pub updated_at: String,
    pub today_expired: bool,
    pub month_expired: bool,
    pub today: Period,
    pub month: Period,
    pub all_time: Period,
}

#[derive(Debug, Clone, Default)]
pub struct Aggregate {
    pub totals: FleetPeriods,
    /// Summed per-day series across all devices (v3 totals, v4 adds the
    /// per-day client/model breakdown). Follows the allTime semantics:
    /// windows never expire, so every record contributes regardless of
    /// freshness.
    pub fleet_daily: BTreeMap<String, DayTotal>,
    pub devices: Vec<DeviceRow>,
}

/// Aggregates deduped records (see `store::read_device_files` for the
/// whitelist + per-device dedup upstream of this). One `now_ms` for the whole
/// pass so expiry judgements cannot straddle a window boundary.
pub fn aggregate_records(records: &[DeviceRecord], now_ms: i64) -> Aggregate {
    let mut agg = Aggregate::default();
    for record in records {
        let today_expired = is_period_expired(record, "today", now_ms);
        let month_expired = is_period_expired(record, "month", now_ms);
        agg.devices.push(DeviceRow {
            device_id: record.device_id.clone(),
            hostname: record.hostname.clone(),
            updated_at: record.updated_at.clone(),
            today_expired,
            month_expired,
            today: record.today.clone(),
            month: record.month.clone(),
            all_time: record.all_time.clone(),
        });
        if !today_expired {
            add_period_into(&mut agg.totals.today, &record.today);
        }
        if !month_expired {
            add_period_into(&mut agg.totals.month, &record.month);
        }
        add_period_into(&mut agg.totals.all_time, &record.all_time);
        for (date, day) in &record.daily {
            let sum = agg.fleet_daily.entry(date.clone()).or_default();
            sum.tokens += day.tokens;
            sum.cost += day.cost;
            for (key, value) in &day.clients {
                *sum.clients.entry(key.clone()).or_insert(0) += value;
            }
            for (key, value) in &day.models {
                *sum.models.entry(key.clone()).or_insert(0) += value;
            }
            for (key, value) in &day.model_costs {
                *sum.model_costs.entry(key.clone()).or_insert(0.0) += value;
            }
        }
    }
    agg.devices.sort_by(|a, b| a.device_id.cmp(&b.device_id));
    // Match the JS aggregate's cost precision so repeated sums stay stable.
    for period in [
        &mut agg.totals.today,
        &mut agg.totals.month,
        &mut agg.totals.all_time,
    ] {
        period.cost_usd = (period.cost_usd * 1_000_000.0).round() / 1_000_000.0;
        for cost in period.model_costs.values_mut() {
            *cost = (*cost * 1_000_000.0).round() / 1_000_000.0;
        }
    }
    for day in agg.fleet_daily.values_mut() {
        day.cost = (day.cost * 1_000_000.0).round() / 1_000_000.0;
        for cost in day.model_costs.values_mut() {
            *cost = (*cost * 1_000_000.0).round() / 1_000_000.0;
        }
    }
    agg
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::record::{PeriodWindows, Window, SCHEMA_VERSION};
    use std::collections::BTreeMap;

    fn period(tokens: i64, cost: f64, clients: &[(&str, i64)], models: &[(&str, i64)]) -> Period {
        Period {
            total_tokens: tokens,
            cost_usd: cost,
            input: tokens / 2,
            output: tokens / 4,
            cache_read: tokens / 4,
            cache_write: 0,
            clients: clients
                .iter()
                .map(|(k, v)| (k.to_string(), *v))
                .collect::<BTreeMap<_, _>>(),
            models: models
                .iter()
                .map(|(k, v)| (k.to_string(), *v))
                .collect::<BTreeMap<_, _>>(),
            model_costs: models
                .iter()
                .map(|(k, v)| (k.to_string(), *v as f64 * cost / tokens.max(1) as f64))
                .collect::<BTreeMap<_, _>>(),
        }
    }

    fn record(device_id: &str, updated_at: &str, today_ends_at: &str, month_ends_at: &str) -> DeviceRecord {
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
                    ends_at: month_ends_at.to_string(),
                },
            },
            today: period(100, 1.0, &[("codex", 100)], &[("gpt-x", 100)]),
            month: period(1000, 10.0, &[("codex", 1000)], &[("gpt-x", 1000)]),
            all_time: period(10000, 100.0, &[("codex", 10000)], &[("gpt-x", 10000)]),
            daily: BTreeMap::new(),
        }
    }

    // 2026-08-25T10:00:00Z
    const NOW_MS: i64 = 1_787_652_000_000;
    // 2026-08-26T00:00:00Z (future relative to NOW_MS)
    const TODAY_OPEN: &str = "2026-08-26T00:00:00.000Z";
    // 2026-08-25T00:00:00Z (past relative to NOW_MS)
    const TODAY_CLOSED: &str = "2026-08-25T00:00:00.000Z";
    // 2026-09-01T00:00:00Z (future)
    const MONTH_OPEN: &str = "2026-09-01T00:00:00.000Z";
    // 2026-08-01T00:00:00Z (past)
    const MONTH_CLOSED: &str = "2026-08-01T00:00:00.000Z";

    #[test]
    fn expired_today_is_excluded_from_totals_but_all_time_never_expires() {
        let fresh = record("host-a", "2026-08-25T09:00:00.000Z", TODAY_OPEN, MONTH_OPEN);
        let expired = record("host-b", "2026-08-24T09:00:00.000Z", TODAY_CLOSED, MONTH_OPEN);
        let agg = aggregate_records(&[fresh, expired], NOW_MS);
        assert_eq!(agg.totals.today.total_tokens, 100, "expired today excluded");
        assert_eq!(agg.totals.month.total_tokens, 2000, "both months open");
        assert_eq!(agg.totals.all_time.total_tokens, 20000, "allTime never expires");
        assert!(agg.devices[1].today_expired);
    }

    #[test]
    fn expired_month_is_excluded_from_month_totals() {
        let fresh = record("host-a", "2026-08-25T09:00:00.000Z", TODAY_OPEN, MONTH_OPEN);
        let old = record("host-b", "2026-07-20T09:00:00.000Z", TODAY_CLOSED, MONTH_CLOSED);
        let agg = aggregate_records(&[fresh, old], NOW_MS);
        assert_eq!(agg.totals.month.total_tokens, 1000, "expired month excluded");
        assert_eq!(agg.totals.all_time.total_tokens, 20000);
        assert!(agg.devices[1].month_expired);
    }

    #[test]
    fn client_and_model_keys_sum_across_devices() {
        let mut a = record("host-a", "2026-08-25T09:00:00.000Z", TODAY_OPEN, MONTH_OPEN);
        let mut b = record("host-b", "2026-08-25T09:30:00.000Z", TODAY_OPEN, MONTH_OPEN);
        a.today = period(100, 1.0, &[("codex", 60), ("zcode", 40)], &[("gpt-x", 100)]);
        b.today = period(200, 2.0, &[("codex", 200)], &[("gpt-x", 150), ("deepseek", 50)]);
        let agg = aggregate_records(&[a, b], NOW_MS);
        assert_eq!(agg.totals.today.total_tokens, 300);
        assert_eq!(agg.totals.today.clients.get("codex"), Some(&260));
        assert_eq!(agg.totals.today.clients.get("zcode"), Some(&40));
        assert_eq!(agg.totals.today.models.get("gpt-x"), Some(&250));
        assert_eq!(agg.totals.today.models.get("deepseek"), Some(&50));
        assert_eq!(agg.totals.today.cost_usd, 3.0);
    }

    #[test]
    fn fleet_cost_rounded_to_six_decimals() {
        let mut a = record("host-a", "2026-08-25T09:00:00.000Z", TODAY_OPEN, MONTH_OPEN);
        let mut b = record("host-b", "2026-08-25T09:30:00.000Z", TODAY_OPEN, MONTH_OPEN);
        a.today.cost_usd = 0.123456789;
        b.today.cost_usd = 0.0000001;
        let agg = aggregate_records(&[a, b], NOW_MS);
        assert_eq!(agg.totals.today.cost_usd, 0.123457);
    }

    #[test]
    fn fleet_daily_sums_across_devices_even_expired() {
        // host-b is stale (both windows closed) yet still contributes its
        // days — the series follows allTime, which never expires.
        let mut a = record("host-a", "2026-08-25T09:00:00.000Z", TODAY_OPEN, MONTH_OPEN);
        let mut b = record("host-b", "2026-08-24T09:00:00.000Z", TODAY_CLOSED, MONTH_OPEN);
        a.daily.insert(
            "2026-08-20".to_string(),
            DayTotal {
                tokens: 70,
                cost: 0.7,
                ..DayTotal::default()
            },
        );
        a.daily.insert(
            "2026-08-21".to_string(),
            DayTotal {
                tokens: 10,
                cost: 0.1,
                ..DayTotal::default()
            },
        );
        b.daily.insert(
            "2026-08-20".to_string(),
            DayTotal {
                tokens: 50,
                cost: 0.5,
                ..DayTotal::default()
            },
        );
        let agg = aggregate_records(&[a, b], NOW_MS);
        assert_eq!(agg.fleet_daily["2026-08-20"].tokens, 120);
        assert_eq!(agg.fleet_daily["2026-08-20"].cost, 1.2);
        assert_eq!(agg.fleet_daily["2026-08-21"].tokens, 10);
    }

    #[test]
    fn fleet_daily_merges_day_breakdowns_across_devices() {
        let mut a = record("host-a", "2026-08-25T09:00:00.000Z", TODAY_OPEN, MONTH_OPEN);
        let mut b = record("host-b", "2026-08-24T09:00:00.000Z", TODAY_CLOSED, MONTH_OPEN);
        a.daily.insert(
            "2026-08-20".to_string(),
            DayTotal {
                tokens: 70,
                cost: 0.7,
                clients: [("codex".to_string(), 70)].into_iter().collect(),
                models: [("gpt-x".to_string(), 70)].into_iter().collect(),
                model_costs: [("gpt-x".to_string(), 0.7)].into_iter().collect(),
            },
        );
        b.daily.insert(
            "2026-08-20".to_string(),
            DayTotal {
                tokens: 50,
                cost: 0.5,
                clients: [("claude".to_string(), 50)].into_iter().collect(),
                models: [("gpt-x".to_string(), 50)].into_iter().collect(),
                model_costs: [("gpt-x".to_string(), 0.5)].into_iter().collect(),
            },
        );
        let agg = aggregate_records(&[a, b], NOW_MS);
        let day = &agg.fleet_daily["2026-08-20"];
        assert_eq!(day.tokens, 120);
        assert_eq!(day.clients.get("codex"), Some(&70));
        assert_eq!(day.clients.get("claude"), Some(&50));
        assert_eq!(day.models.get("gpt-x"), Some(&120), "same model sums across hosts");
        assert_eq!(day.model_costs.get("gpt-x"), Some(&1.2));
    }

    #[test]
    fn devices_sorted_by_device_id() {
        let b = record("host-b", "2026-08-25T09:00:00.000Z", TODAY_OPEN, MONTH_OPEN);
        let a = record("host-a", "2026-08-25T09:00:00.000Z", TODAY_OPEN, MONTH_OPEN);
        let agg = aggregate_records(&[b, a], NOW_MS);
        let ids: Vec<&str> = agg.devices.iter().map(|d| d.device_id.as_str()).collect();
        assert_eq!(ids, ["host-a", "host-b"]);
    }

    #[test]
    fn store_pipeline_dedups_double_key_and_filters_whitelist_before_aggregate() {
        let dir = std::env::temp_dir().join(format!("tokenmon-agg-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let fresh = record("host-a", "2026-08-25T09:30:00.000Z", TODAY_OPEN, MONTH_OPEN);
        let stale_dup = record("host-a", "2026-08-25T08:00:00.000Z", TODAY_OPEN, MONTH_OPEN);
        let other = record("host-b", "2026-08-25T09:00:00.000Z", TODAY_CLOSED, MONTH_OPEN);
        for (name, rec) in [
            ("host-a.json", &fresh),
            ("host-a.old.json", &stale_dup), // same deviceId, older updatedAt
            ("host-b.json", &other),
            ("UPPER.json", &other),          // whitelist violation
            ("notes.txt", &other),           // not json
        ] {
            std::fs::write(dir.join(name), serde_json::to_string(rec).unwrap()).unwrap();
        }
        let records = crate::store::read_device_files(&dir);
        assert_eq!(records.len(), 2, "whitelist + dedup");
        assert_eq!(records[0].updated_at, "2026-08-25T09:30:00.000Z", "newest wins");
        let agg = aggregate_records(&records, NOW_MS);
        assert_eq!(agg.totals.today.total_tokens, 100, "only fresh host-a counted");
        assert_eq!(agg.totals.all_time.total_tokens, 20000);
        assert_eq!(agg.devices.len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
