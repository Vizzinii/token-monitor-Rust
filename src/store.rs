//! Local persistence: atomic write with retry, and the read side with the
//! filename whitelist + per-device dedup that aggregation will rely on (M3).

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::record::DeviceRecord;

/// Filename whitelist (hard rule 3): only `^[a-z0-9._-]+\.json$` is parsed;
/// no blacklist of "conflicting" suffixes.
pub fn is_valid_device_file_name(name: &str) -> bool {
    let Some(stem) = name.strip_suffix(".json") else {
        return false;
    };
    if stem.is_empty() {
        return false;
    }
    stem.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.' || b == b'_' || b == b'-')
}

/// Atomic write `tmp -> rename`, retried 3x100ms for transient lockups such
/// as a netdisk client briefly holding the file (hard rule 4). The mirror
/// write (M4) sits on top of this and must never roll back a successful
/// local write.
pub fn write_device_file(record: &DeviceRecord, dir: &Path) -> io::Result<PathBuf> {
    fs::create_dir_all(dir)?;
    let target = dir.join(format!("{}.json", record.device_id));
    let tmp = dir.join(format!("{}.json.tmp", record.device_id));
    let body = serde_json::to_string_pretty(record)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;

    let mut last_err = None;
    for attempt in 0..3 {
        match write_then_rename(&tmp, &target, &body) {
            Ok(()) => return Ok(target),
            Err(err) => {
                last_err = Some(err);
                if attempt < 2 {
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
        }
    }
    Err(last_err.unwrap_or_else(|| io::Error::other("write failed")))
}

fn write_then_rename(tmp: &Path, target: &Path, body: &str) -> io::Result<()> {
    fs::write(tmp, body)?;
    fs::rename(tmp, target)
}

/// Reads every whitelisted device file, keeping the newest `updatedAt` per
/// `deviceId`. Unparseable files are skipped (and reported via `warn`).
pub fn read_device_files(dir: &Path) -> Vec<DeviceRecord> {
    let mut by_device: std::collections::HashMap<String, (i64, DeviceRecord)> =
        std::collections::HashMap::new();
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(_) => return Vec::new(),
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !is_valid_device_file_name(name) {
            continue;
        }
        let Ok(content) = fs::read_to_string(&path) else {
            continue;
        };
        let Ok(record) = serde_json::from_str::<DeviceRecord>(&content) else {
            eprintln!("[tokenmon] skipping unparseable device file: {}", path.display());
            continue;
        };
        let updated_at = chrono::DateTime::parse_from_rfc3339(&record.updated_at)
            .map(|dt| dt.timestamp_millis())
            .unwrap_or(0);
        match by_device.get(&record.device_id) {
            Some((existing_ms, _)) if *existing_ms >= updated_at => continue,
            _ => {
                by_device.insert(record.device_id.clone(), (updated_at, record));
            }
        }
    }
    let mut records: Vec<DeviceRecord> = by_device.into_values().map(|(_, r)| r).collect();
    records.sort_by(|a, b| a.device_id.cmp(&b.device_id));
    records
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::record::{Period, PeriodWindows, Window, SCHEMA_VERSION};

    fn record(device_id: &str, updated_at: &str) -> DeviceRecord {
        DeviceRecord {
            schema_version: SCHEMA_VERSION,
            device_id: device_id.to_string(),
            hostname: "HOST".to_string(),
            platform: "win32-x64".to_string(),
            updated_at: updated_at.to_string(),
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
            today: Period::default(),
            month: Period::default(),
            all_time: Period::default(),
        }
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("tokenmon-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn whitelist_accepts_plain_names_and_rejects_others() {
        assert!(is_valid_device_file_name("desktop-a-3f8a2c.json"));
        assert!(is_valid_device_file_name("a.b_c-d.json"));
        assert!(!is_valid_device_file_name("Desktop.json")); // uppercase
        assert!(!is_valid_device_file_name("bad name!.json"));
        assert!(!is_valid_device_file_name("backup.txt.json.tmp"));
        assert!(!is_valid_device_file_name(".json"));
    }

    #[test]
    fn roundtrip_write_then_read() {
        let dir = temp_dir("roundtrip");
        let rec = record("host-a-123456", "2026-08-25T02:00:00.000Z");
        let path = write_device_file(&rec, &dir).unwrap();
        assert!(path.ends_with("host-a-123456.json"));
        let read = read_device_files(&dir);
        assert_eq!(read.len(), 1);
        assert_eq!(read[0].device_id, "host-a-123456");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn dedup_keeps_newest_updated_at_per_device() {
        let dir = temp_dir("dedup");
        write_device_file(&record("host-a", "2026-08-25T01:00:00.000Z"), &dir).unwrap();
        write_device_file(&record("host-a", "2026-08-25T03:00:00.000Z"), &dir).unwrap();
        write_device_file(&record("host-b", "2026-08-25T02:00:00.000Z"), &dir).unwrap();
        let read = read_device_files(&dir);
        assert_eq!(read.len(), 2);
        let a = read.iter().find(|r| r.device_id == "host-a").unwrap();
        assert_eq!(a.updated_at, "2026-08-25T03:00:00.000Z");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn read_skips_whitelist_violations_and_dirs() {
        let dir = temp_dir("whitelist");
        fs::create_dir_all(&dir).unwrap();
        write_device_file(&record("host-a", "2026-08-25T02:00:00.000Z"), &dir).unwrap();
        fs::write(dir.join("UPPER.json"), "{}").unwrap();
        fs::write(dir.join("junk.txt"), "{}").unwrap();
        fs::create_dir_all(dir.join("subdir.json")).unwrap();
        let read = read_device_files(&dir);
        assert_eq!(read.len(), 1);
        assert_eq!(read[0].device_id, "host-a");
        let _ = fs::remove_dir_all(&dir);
    }
}
