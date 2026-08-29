//! Wire model and pure period functions.
//!
//! Every serde struct here is `camelCase` on the wire (hard rule 2). The
//! golden-file test locks this shape. Token totals always come from
//! tokscale-core's authoritative `DailyTotals.tokens` (hard rule 1); the
//! input/output/cacheRead/cacheWrite components and the clients/models maps
//! are kept for display and never summed up to form a total.

use chrono::{DateTime, Datelike, Local, Months, NaiveDate, SecondsFormat, TimeZone, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const SCHEMA_VERSION: u32 = 4;

/// One host's usage snapshot, written to `devices/<deviceId>.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceRecord {
    pub schema_version: u32,
    pub device_id: String,
    pub hostname: String,
    pub platform: String,
    pub updated_at: String,
    pub period_windows: PeriodWindows,
    pub today: Period,
    pub month: Period,
    pub all_time: Period,
    /// Per-day totals plus the per-day client/model breakdown (schema v4),
    /// local calendar day keys — the allTime window expanded one entry per
    /// day, feeding the trend charts and the per-day model/client views.
    /// Missing on older records, so reads must default (the next scan
    /// rewrites it).
    #[serde(default)]
    pub daily: BTreeMap<String, DayTotal>,
}

/// One calendar day's authoritative totals for the trend series (v3),
/// extended in v4 with the per-day client/model breakdown so the by-model
/// and by-client tables can be filtered to a single day. The maps carry the
/// same semantics as `Period`'s (per-key tokens close over `tokens`) and
/// merge additively across devices like the period maps. The breakdown is
/// missing on v3 records, so reads must default — the next full-history scan
/// rewrites it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DayTotal {
    pub tokens: i64,
    pub cost: f64,
    /// Added in schema v4; missing on v3 records, so reads must default.
    #[serde(default)]
    pub clients: BTreeMap<String, i64>,
    #[serde(default)]
    pub models: BTreeMap<String, i64>,
    #[serde(default)]
    pub model_costs: BTreeMap<String, f64>,
}

/// Wall-clock windows the producing device stamped each snapshot with.
/// `endsAt` is the UTC instant the window ends (next local midnight / next
/// month start), so an aggregator on any clock can expire a frozen snapshot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeriodWindows {
    pub today: Window,
    pub month: Window,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Window {
    pub key: String,
    pub ends_at: String,
}

/// One usage window. `clients`/`models` map a normalized key to its token
/// total; both close over `total_tokens` by construction. `model_costs` maps
/// a model to its share of `cost_usd` (tokscale's per-model cost, which
/// already reflects custom pricing); it has the same key set as `models` and
/// is additive across devices like the token maps.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Period {
    pub total_tokens: i64,
    pub cost_usd: f64,
    pub input: i64,
    pub output: i64,
    pub cache_read: i64,
    pub cache_write: i64,
    pub clients: BTreeMap<String, i64>,
    pub models: BTreeMap<String, i64>,
    /// Added in schema v2; missing on v1 records, so reads must default.
    #[serde(default)]
    pub model_costs: BTreeMap<String, f64>,
}

/// Local calendar-day key for `now`, e.g. "2026-08-25".
fn local_day_key(now: DateTime<Local>) -> String {
    now.format("%Y-%m-%d").to_string()
}

/// Local calendar-month key for `now`, e.g. "2026-08".
fn local_month_key(now: DateTime<Local>) -> String {
    now.format("%Y-%m").to_string()
}

fn iso_utc(date: DateTime<Utc>) -> String {
    date.to_rfc3339_opts(SecondsFormat::Millis, true)
}

/// Port of `src/shared/collector.js` `computePeriodWindows`:
/// today ends at the next local midnight, month at the next month start,
/// both stamped as UTC instants. The caller passes one `now` for the whole
/// collection pass (hard rule 5).
pub fn compute_period_windows(now: DateTime<Local>) -> PeriodWindows {
    let date = now.date_naive();
    let next_midnight = date.succ_opt().unwrap_or(date);
    let today_end = next_midnight
        .and_hms_opt(0, 0, 0)
        .and_then(|d| Local.from_local_datetime(&d).earliest())
        .map(|d| d.with_timezone(&Utc));
    let today_ends_at = today_end
        .map(iso_utc)
        .unwrap_or_else(|| iso_utc(Utc::now()));

    let month_start = NaiveDate::from_ymd_opt(date.year(), date.month(), 1).unwrap_or(date);
    let next_month = month_start.checked_add_months(Months::new(1)).unwrap_or(month_start);
    let month_end = next_month
        .and_hms_opt(0, 0, 0)
        .and_then(|d| Local.from_local_datetime(&d).earliest())
        .map(|d| d.with_timezone(&Utc));
    let month_ends_at = month_end
        .map(iso_utc)
        .unwrap_or_else(|| iso_utc(Utc::now()));

    PeriodWindows {
        today: Window {
            key: local_day_key(now),
            ends_at: today_ends_at,
        },
        month: Window {
            key: local_month_key(now),
            ends_at: month_ends_at,
        },
    }
}

fn parse_utc_ms(value: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|dt| dt.with_timezone(&Utc).timestamp_millis())
}

fn parse_updated_at_ms(record: &DeviceRecord) -> Option<i64> {
    parse_utc_ms(&record.updated_at)
}

fn utc_day_key_ms(ms: i64) -> String {
    DateTime::<Utc>::from_timestamp_millis(ms)
        .map(|dt| dt.format("%Y-%m-%d").to_string())
        .unwrap_or_default()
}

fn utc_month_key_ms(ms: i64) -> String {
    DateTime::<Utc>::from_timestamp_millis(ms)
        .map(|dt| dt.format("%Y-%m").to_string())
        .unwrap_or_default()
}

/// Port of `src/shared/usage.js` `isPeriodExpired`:
/// allTime is cumulative and never expires. today/month use the device-local
/// `endsAt` when present; records without `periodWindows` fall back to a
/// UTC day/month comparison against the snapshot timestamp.
pub fn is_period_expired(record: &DeviceRecord, period_name: &str, now_ms: i64) -> bool {
    if period_name == "allTime" {
        return false;
    }
    let ends_at = match period_name {
        "today" => Some(&record.period_windows.today.ends_at),
        "month" => Some(&record.period_windows.month.ends_at),
        _ => None,
    };
    if let Some(ends_at) = ends_at {
        if let Some(end_ms) = parse_utc_ms(ends_at) {
            return now_ms >= end_ms;
        }
    }
    let Some(recorded_at) = parse_updated_at_ms(record) else {
        return false;
    };
    if period_name == "today" {
        return utc_day_key_ms(recorded_at) != utc_day_key_ms(now_ms);
    }
    if period_name == "month" {
        return utc_month_key_ms(recorded_at) != utc_month_key_ms(now_ms);
    }
    false
}

/// Port of `src/shared/usage.js` `addPeriodInto`: sums every scalar and merges
/// the per-key maps of `source` into `target`.
pub fn add_period_into(target: &mut Period, source: &Period) {
    target.total_tokens += source.total_tokens;
    target.cost_usd += source.cost_usd;
    target.input += source.input;
    target.output += source.output;
    target.cache_read += source.cache_read;
    target.cache_write += source.cache_write;
    for (key, value) in &source.clients {
        *target.clients.entry(key.clone()).or_insert(0) += value;
    }
    for (key, value) in &source.models {
        *target.models.entry(key.clone()).or_insert(0) += value;
    }
    for (key, value) in &source.model_costs {
        *target.model_costs.entry(key.clone()).or_insert(0.0) += value;
    }
}

/// Port of `src/shared/config.js` `defaultDeviceId` (hostname part only):
/// lowercase, fold runs of non `[a-z0-9_-]` chars into a single `-`, trim
/// leading/trailing dashes, fall back to "device".
pub fn device_id_from_hostname(hostname: &str) -> String {
    let lower = hostname.to_lowercase();
    let mut out = String::with_capacity(lower.len());
    let mut pending_dash = false;
    for ch in lower.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            if pending_dash && !out.is_empty() {
                out.push('-');
            }
            pending_dash = false;
            out.push(ch);
        } else {
            pending_dash = true;
        }
    }
    if pending_dash && !out.is_empty() {
        out.push('-');
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() {
        "device".to_string()
    } else {
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn record_with(updated_at: &str, windows: Option<PeriodWindows>) -> DeviceRecord {
        DeviceRecord {
            schema_version: SCHEMA_VERSION,
            device_id: "host-abcdef".to_string(),
            hostname: "HOST".to_string(),
            platform: "win32-x64".to_string(),
            updated_at: updated_at.to_string(),
            period_windows: windows.unwrap_or(PeriodWindows {
                today: Window {
                    key: "2026-08-25".to_string(),
                    ends_at: "2026-08-26T00:00:00.000Z".to_string(),
                },
                month: Window {
                    key: "2026-08".to_string(),
                    ends_at: "2026-09-01T00:00:00.000Z".to_string(),
                },
            }),
            today: Period::default(),
            month: Period::default(),
            all_time: Period::default(),
            daily: BTreeMap::new(),
        }
    }

    fn local_at(y: i32, m: u32, d: u32, h: u32, min: u32) -> DateTime<Local> {
        Local
            .with_ymd_and_hms(y, m, d, h, min, 0)
            .earliest()
            .expect("valid local datetime")
    }

    #[test]
    fn period_windows_crosses_local_midnight() {
        let now = local_at(2026, 8, 25, 9, 30);
        let w = compute_period_windows(now);
        assert_eq!(w.today.key, "2026-08-25");
        assert_eq!(w.month.key, "2026-08");
        let today_end = parse_utc_ms(&w.today.ends_at).unwrap();
        // endsAt is the instant of next *local* midnight expressed in UTC;
        // this machine's local offset makes it 16:00Z the previous day (UTC+8).
        assert!(today_end > now.timestamp_millis());
        let month_end = parse_utc_ms(&w.month.ends_at).unwrap();
        assert!(month_end > today_end);
    }

    #[test]
    fn period_windows_at_month_edge() {
        let now = local_at(2026, 12, 31, 23, 59);
        let w = compute_period_windows(now);
        assert_eq!(w.today.key, "2026-12-31");
        assert_eq!(w.month.key, "2026-12");
        // endsAt is the next *local* midnight converted to UTC, so derive the
        // expectation through the same local zone instead of hardcoding an
        // offset-dependent instant.
        let expected = NaiveDate::from_ymd_opt(2027, 1, 1)
            .unwrap()
            .and_hms_opt(0, 0, 0)
            .and_then(|d| Local.from_local_datetime(&d).earliest())
            .unwrap()
            .with_timezone(&Utc)
            .format("%Y-%m-%dT%H:%M:%S")
            .to_string();
        let month_end = DateTime::<Utc>::from_timestamp_millis(parse_utc_ms(&w.month.ends_at).unwrap())
            .unwrap()
            .format("%Y-%m-%dT%H:%M:%S")
            .to_string();
        assert_eq!(month_end, expected);
    }

    #[test]
    fn all_time_never_expires() {
        let rec = record_with("2020-01-01T00:00:00.000Z", None);
        assert!(!is_period_expired(&rec, "allTime", i64::MAX));
    }

    #[test]
    fn today_expires_at_ends_at() {
        let rec = record_with("2026-08-25T00:00:00.000Z", None);
        // endsAt = 2026-08-26T00:00:00.000Z = 1787702400000 ms
        assert!(!is_period_expired(&rec, "today", 1_787_702_399_999));
        assert!(is_period_expired(&rec, "today", 1_787_702_400_000));
    }

    #[test]
    fn month_expires_at_ends_at() {
        let rec = record_with("2026-08-25T00:00:00.000Z", None);
        // endsAt = 2026-09-01T00:00:00.000Z = 1788220800000 ms
        assert!(!is_period_expired(&rec, "month", 1_788_220_799_999));
        assert!(is_period_expired(&rec, "month", 1_788_220_800_000));
    }

    #[test]
    fn fallback_expiry_uses_utc_keys_when_ends_at_unparseable() {
        // A window whose endsAt cannot be parsed falls back to comparing the
        // snapshot's UTC day/month against now (the JS behaviour for records
        // that predate periodWindows).
        let rec = record_with("2026-08-24T00:00:00.000Z", Some(PeriodWindows {
            today: Window {
                key: "2026-08-24".to_string(),
                ends_at: "not-a-timestamp".to_string(),
            },
            month: Window {
                key: "2026-08".to_string(),
                ends_at: "not-a-timestamp".to_string(),
            },
        }));
        let now_ms = Utc
            .with_ymd_and_hms(2026, 8, 25, 0, 0, 0)
            .unwrap()
            .timestamp_millis();
        assert!(is_period_expired(&rec, "today", now_ms));
        // Same UTC month but different day: today expired, month not.
        assert!(!is_period_expired(&rec, "month", now_ms));
    }

    #[test]
    fn add_period_merges_scalars_and_maps() {
        let mut target = Period {
            total_tokens: 10,
            cost_usd: 0.5,
            input: 5,
            output: 5,
            cache_read: 0,
            cache_write: 0,
            clients: [("claude".to_string(), 10)].into_iter().collect(),
            models: [("m1".to_string(), 10)].into_iter().collect(),
            model_costs: [("m1".to_string(), 0.5)].into_iter().collect(),
        };
        let source = Period {
            total_tokens: 20,
            cost_usd: 1.5,
            input: 10,
            output: 5,
            cache_read: 5,
            cache_write: 0,
            clients: [("claude".to_string(), 5), ("codex".to_string(), 15)]
                .into_iter()
                .collect(),
            models: [("m1".to_string(), 20)].into_iter().collect(),
            model_costs: [("m1".to_string(), 1.0), ("m2".to_string(), 0.5)]
                .into_iter()
                .collect(),
        };
        add_period_into(&mut target, &source);
        assert_eq!(target.total_tokens, 30);
        assert_eq!(target.cost_usd, 2.0);
        assert_eq!(target.input, 15);
        assert_eq!(target.cache_read, 5);
        assert_eq!(target.clients.get("claude"), Some(&15));
        assert_eq!(target.clients.get("codex"), Some(&15));
        assert_eq!(target.models.get("m1"), Some(&30));
        assert_eq!(target.model_costs.get("m1"), Some(&1.5), "model costs sum across periods");
        assert_eq!(target.model_costs.get("m2"), Some(&0.5));
    }

    #[test]
    fn v1_record_without_model_costs_still_deserializes() {
        // A schema-v1 file predates modelCosts; the field must default to
        // empty instead of failing the read.
        let json = r#"{"totalTokens":100,"costUsd":0.5,"input":50,"output":25,"cacheRead":25,"cacheWrite":0,"clients":{"codex":100},"models":{"gpt-x":100}}"#;
        let period: Period = serde_json::from_str(json).unwrap();
        assert_eq!(period.total_tokens, 100);
        assert!(period.model_costs.is_empty(), "missing modelCosts defaults to empty");
    }

    #[test]
    fn hostname_normalization() {
        assert_eq!(device_id_from_hostname("DESKTOP-A"), "desktop-a");
        assert_eq!(device_id_from_hostname("My Pc!"), "my-pc");
        assert_eq!(device_id_from_hostname("a__b--c"), "a__b--c");
        assert_eq!(device_id_from_hostname("日本語"), "device");
        assert_eq!(device_id_from_hostname(""), "device");
    }

    #[test]
    fn wire_fields_are_camel_case() {
        let rec = record_with("2026-08-25T00:00:00.000Z", None);
        let json = serde_json::to_value(&rec).unwrap();
        let obj = json.as_object().unwrap();
        for key in [
            "schemaVersion",
            "deviceId",
            "hostname",
            "platform",
            "updatedAt",
            "periodWindows",
            "today",
            "month",
            "allTime",
        ] {
            assert!(obj.contains_key(key), "missing camelCase key {key}");
        }
        let today = obj["today"].as_object().unwrap();
        for key in [
            "totalTokens",
            "costUsd",
            "input",
            "output",
            "cacheRead",
            "cacheWrite",
            "clients",
            "models",
            "modelCosts",
        ] {
            assert!(today.contains_key(key), "missing camelCase key {key}");
        }
        let windows = obj["periodWindows"].as_object().unwrap();
        assert!(windows["today"].as_object().unwrap().contains_key("endsAt"));
    }
}
