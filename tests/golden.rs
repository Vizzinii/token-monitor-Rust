//! Golden-file test: locks the wire schema (hard rule 2). The serialized
//! record must deserialize to exactly the committed golden JSON — same keys,
//! same values — so a renamed field, a dropped field, or a new field all
//! fail here before they can silently corrupt the multi-device aggregation.

use tokenmon::record::{DeviceRecord, DayTotal, Period, PeriodWindows, Window, SCHEMA_VERSION};

fn canonical_record() -> DeviceRecord {
    DeviceRecord {
        schema_version: SCHEMA_VERSION,
        device_id: "desktop-a-3f8a2c".to_string(),
        hostname: "DESKTOP-A".to_string(),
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
        today: period(100, 0.5),
        month: period(1000, 5.0),
        all_time: period(10000, 50.0),
        daily: [
            (
                "2026-08-25".to_string(),
                DayTotal {
                    tokens: 10000,
                    cost: 50.0,
                    clients: [("codex".to_string(), 10000)].into_iter().collect(),
                    models: [("gpt-x".to_string(), 10000)].into_iter().collect(),
                    model_costs: [("gpt-x".to_string(), 50.0)].into_iter().collect(),
                },
            ),
            (
                "2026-08-24".to_string(),
                DayTotal {
                    tokens: 7500,
                    cost: 37.5,
                    clients: [("codex".to_string(), 7500)].into_iter().collect(),
                    models: [("gpt-x".to_string(), 7500)].into_iter().collect(),
                    model_costs: [("gpt-x".to_string(), 37.5)].into_iter().collect(),
                },
            ),
        ]
        .into_iter()
        .collect(),
    }
}

fn period(tokens: i64, cost: f64) -> Period {
    Period {
        total_tokens: tokens,
        cost_usd: cost,
        input: tokens / 2,
        output: tokens / 4,
        cache_read: tokens / 4,
        cache_write: 0,
        clients: [("codex".to_string(), tokens)].into_iter().collect(),
        models: [("gpt-x".to_string(), tokens)].into_iter().collect(),
        model_costs: [("gpt-x".to_string(), cost)].into_iter().collect(),
    }
}

#[test]
fn serialization_matches_golden_file() {
    let record = canonical_record();
    let actual = serde_json::to_value(&record).unwrap();
    let golden: serde_json::Value =
        serde_json::from_str(include_str!("golden/device.json")).unwrap();

    let actual_obj = actual.as_object().unwrap();
    let golden_obj = golden.as_object().unwrap();
    assert_eq!(
        actual_obj.keys().collect::<Vec<_>>(),
        golden_obj.keys().collect::<Vec<_>>(),
        "top-level schema drifted from the golden file"
    );
    assert_eq!(actual, golden, "record no longer matches the golden file");
}

#[test]
fn golden_file_uses_camel_case_fields() {
    let golden: serde_json::Value =
        serde_json::from_str(include_str!("golden/device.json")).unwrap();
    let obj = golden.as_object().unwrap();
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
        "daily",
    ] {
        assert!(obj.contains_key(key), "golden missing {key}");
    }
    assert!(!obj.contains_key("schema_version"), "snake_case leaked into schema");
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
        assert!(today.contains_key(key), "golden period missing {key}");
    }
    let windows = obj["periodWindows"].as_object().unwrap();
    assert!(windows["today"].as_object().unwrap().contains_key("endsAt"));
    assert!(windows["today"].as_object().unwrap().contains_key("key"));
}

#[test]
fn golden_daily_entries_use_camel_case_fields() {
    let golden: serde_json::Value =
        serde_json::from_str(include_str!("golden/device.json")).unwrap();
    let days = golden["daily"].as_object().expect("daily map present");
    assert!(!days.is_empty(), "golden should lock the daily shape");
    for day in days.values() {
        let day = day.as_object().unwrap();
        for key in ["tokens", "cost", "clients", "models", "modelCosts"] {
            assert!(day.contains_key(key), "DayTotal missing {key}");
        }
        assert_eq!(day.len(), 5, "DayTotal grew keys without a golden update");
    }
}

/// Older device files (schema v1/v2) carry no `daily`; they must read as an
/// empty series so a mixed-version fleet keeps aggregating until every host
/// rewrites its record.
#[test]
fn older_records_without_daily_read_as_empty_map() {
    let mut v: serde_json::Value =
        serde_json::from_str(include_str!("golden/device.json")).unwrap();
    let obj = v.as_object_mut().unwrap();
    obj.remove("daily");
    obj.insert("schemaVersion".to_string(), serde_json::json!(2));
    let record: DeviceRecord = serde_json::from_value(v).expect("v2 record deserializes");
    assert!(record.daily.is_empty());
}
