//! Local persistence: atomic write with retry, the read side with the
//! filename whitelist + per-device dedup that aggregation relies on (M3),
//! and the optional netdisk mirror (M4).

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

/// Minimum gap between netdisk mirror writes when nothing changed: the
/// mirror doubles as a liveness heartbeat, refreshed at most every 5 minutes.
pub const MIRROR_MIN_INTERVAL: Duration = Duration::from_secs(5 * 60);

/// Usage payload of a record, for change comparison: `updatedAt` is scan
/// metadata and changes on every tick, so it must not count as a substantive
/// change — otherwise the mirror would rewrite on every 60s scan and the
/// throttle below would never engage.
fn usage_signature(record: &DeviceRecord) -> io::Result<serde_json::Value> {
    let mut value = serde_json::to_value(record)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    if let Some(obj) = value.as_object_mut() {
        obj.remove("updatedAt");
    }
    Ok(value)
}

/// Mirrors `record` into `dir` (typically a netdisk-synced folder) under the
/// same `<deviceId>.json` name as the local copy. Writes only on a substantive
/// change (usage windows differ) or when the last mirror is older than
/// `min_interval` (heartbeat); returns whether a write happened. Runs after
/// the local write succeeded and never rolls it back (hard rule 4).
pub fn sync_mirror(record: &DeviceRecord, dir: &Path, min_interval: Duration) -> io::Result<bool> {
    let target = dir.join(format!("{}.json", record.device_id));
    let unchanged = fs::read_to_string(&target)
        .ok()
        .and_then(|existing| serde_json::from_str::<serde_json::Value>(&existing).ok())
        .map(|mut existing| {
            if let Some(obj) = existing.as_object_mut() {
                obj.remove("updatedAt");
            }
            existing == usage_signature(record).unwrap_or_default()
        })
        .unwrap_or(false);
    if unchanged {
        let fresh = fs::metadata(&target)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|modified| modified.elapsed().ok());
        if fresh.is_none_or(|age| age < min_interval) {
            return Ok(false);
        }
    }
    write_device_file(record, dir)?;
    Ok(true)
}

/// Outcome of the optional netdisk mirror step of `persist`. The mirror runs
/// after the local write and can never fail the collection tick itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MirrorOutcome {
    /// `TOKENMON_NETDISK_DIR` is unset; nothing was written outside the local
    /// data dir (M4 acceptance: no extra writes when unset).
    NotConfigured,
    /// Content was unchanged and the mirror was fresh, so the write was
    /// throttled away (the heartbeat will refresh it later if needed).
    Unchanged,
    /// The mirror file was written (new file, changed content, or stale).
    Written,
    /// Mirroring failed; the local write stands (hard rule 4: mirror failure
    /// is logged and never rolls back or fails the local success).
    Failed(String),
}

/// One collection tick's persistence: write the record locally (atomic,
/// retried), then mirror it into `netdisk` when one is configured. A mirror
/// failure is folded into `MirrorOutcome::Failed` — the function only errors
/// when the *local* write fails.
pub fn persist(
    record: &DeviceRecord,
    data_dir: &Path,
    netdisk: Option<&Path>,
) -> io::Result<(PathBuf, MirrorOutcome)> {
    let path = write_device_file(record, data_dir)?;
    let Some(dir) = netdisk else {
        return Ok((path, MirrorOutcome::NotConfigured));
    };
    match sync_mirror(record, dir, MIRROR_MIN_INTERVAL) {
        Ok(true) => Ok((path, MirrorOutcome::Written)),
        Ok(false) => Ok((path, MirrorOutcome::Unchanged)),
        Err(err) => Ok((path, MirrorOutcome::Failed(err.to_string()))),
    }
}

/// Reads every whitelisted device file across `dirs`, keeping the newest
/// `updatedAt` per `deviceId`. The TUI passes the local data dir plus the
/// netdisk mirror dir (M5): this host's own record and the copies other hosts
/// mirrored into the shared folder merge into one fleet, and a host whose
/// record exists in both places collapses to the newer one.
pub fn read_device_files_from(dirs: &[&Path]) -> Vec<DeviceRecord> {
    let mut by_device: std::collections::HashMap<String, (i64, DeviceRecord)> =
        std::collections::HashMap::new();
    for dir in dirs {
        let Ok(entries) = fs::read_dir(dir) else {
            continue;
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
                // The data dirs also hold non-device JSON (model-pricing.json,
                // trae-local.json, …) that passes the filename whitelist. A
                // file without a `deviceId` key is not a device record at all —
                // skip it silently instead of alarming the user. Only a file
                // that looks like a device record but fails to parse deserves
                // a warning.
                let looks_like_device = serde_json::from_str::<serde_json::Value>(&content)
                    .ok()
                    .map(|v| v.get("deviceId").is_some())
                    .unwrap_or(false);
                if looks_like_device {
                    eprintln!("[tokenmon] skipping unparseable device file: {}", path.display());
                }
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
    }
    let mut records: Vec<DeviceRecord> = by_device.into_values().map(|(_, r)| r).collect();
    records.sort_by(|a, b| a.device_id.cmp(&b.device_id));
    records
}

/// Reads every whitelisted device file in one directory (see
/// `read_device_files_from` for the shared semantics).
pub fn read_device_files(dir: &Path) -> Vec<DeviceRecord> {
    read_device_files_from(&[dir])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::record::{Period, PeriodWindows, Window, SCHEMA_VERSION};

    use std::collections::BTreeMap;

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
            daily: BTreeMap::new(),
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
    fn non_device_json_in_data_dirs_is_skipped_silently() {
        // The data dirs legitimately hold model-pricing.json / trae-local.json
        // (whitelisted names, not device records); they must not surface as
        // records, and a broken device-like file must not be returned either.
        let dir = temp_dir("non-device-json");
        write_device_file(&record("host-a-123456", "2026-08-25T02:00:00.000Z"), &dir).unwrap();
        fs::write(dir.join("model-pricing.json"), r#"{"models":{}}"#).unwrap();
        fs::write(
            dir.join("trae-local.json"),
            r#"{"client":"trae","days":[]}"#,
        )
        .unwrap();
        fs::write(
            dir.join("broken-device.json"),
            r#"{"deviceId":"host-x","no":"toolong"}"#,
        )
        .unwrap();
        let read = read_device_files_from(&[&dir]);
        assert_eq!(read.len(), 1, "only the valid device record is returned");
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

    #[test]
    fn read_merges_dirs_and_dedups_across_them() {
        let local = temp_dir("union-local");
        let shared = temp_dir("union-shared");
        // This host's own record exists in both places; the shared folder also
        // carries another host's mirror. The union must keep one host-a (the
        // newer one) and both host-a/host-b.
        write_device_file(&record("host-a", "2026-08-25T03:00:00.000Z"), &local).unwrap();
        write_device_file(&record("host-a", "2026-08-25T01:00:00.000Z"), &shared).unwrap();
        write_device_file(&record("host-b", "2026-08-25T02:00:00.000Z"), &shared).unwrap();
        let read = read_device_files_from(&[&local, &shared]);
        assert_eq!(read.len(), 2, "host-a deduped across dirs");
        let a = read.iter().find(|r| r.device_id == "host-a").unwrap();
        assert_eq!(a.updated_at, "2026-08-25T03:00:00.000Z", "newest wins across dirs");
        assert!(read.iter().any(|r| r.device_id == "host-b"));
        let _ = fs::remove_dir_all(&local);
        let _ = fs::remove_dir_all(&shared);
    }

    #[test]
    fn persist_writes_local_and_mirror_with_identical_content() {
        let data = temp_dir("persist-local");
        let netdisk = temp_dir("persist-netdisk");
        let rec = record("host-a-123456", "2026-08-25T02:00:00.000Z");
        let (path, outcome) = persist(&rec, &data, Some(&netdisk)).unwrap();
        assert_eq!(outcome, MirrorOutcome::Written);
        assert!(path.ends_with("host-a-123456.json"));
        let local = fs::read_to_string(data.join("host-a-123456.json")).unwrap();
        let mirror = fs::read_to_string(netdisk.join("host-a-123456.json")).unwrap();
        assert_eq!(local, mirror, "mirror content must match the local record");
        let _ = fs::remove_dir_all(&data);
        let _ = fs::remove_dir_all(&netdisk);
    }

    #[test]
    fn persist_without_netdisk_creates_nothing_extra() {
        let data = temp_dir("persist-nonet");
        let netdisk = temp_dir("persist-nonet-dir");
        let rec = record("host-a", "2026-08-25T02:00:00.000Z");
        let (_, outcome) = persist(&rec, &data, None).unwrap();
        assert_eq!(outcome, MirrorOutcome::NotConfigured);
        assert!(!netdisk.exists(), "no netdisk dir may be created when unset");
        let _ = fs::remove_dir_all(&data);
    }

    #[test]
    fn mirror_throttles_identical_content_when_fresh() {
        let netdisk = temp_dir("throttle-fresh");
        let rec = record("host-a", "2026-08-25T02:00:00.000Z");
        assert_eq!(sync_mirror(&rec, &netdisk, Duration::from_secs(60)).unwrap(), true);
        let mtime_before = fs::metadata(netdisk.join("host-a.json")).unwrap().modified().unwrap();
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(sync_mirror(&rec, &netdisk, Duration::from_secs(60)).unwrap(), false);
        let mtime_after = fs::metadata(netdisk.join("host-a.json")).unwrap().modified().unwrap();
        assert_eq!(mtime_before, mtime_after, "throttled mirror must not rewrite the file");
        let _ = fs::remove_dir_all(&netdisk);
    }

    #[test]
    fn mirror_writes_when_content_changed() {
        let netdisk = temp_dir("throttle-changed");
        let rec1 = record("host-a", "2026-08-25T02:00:00.000Z");
        assert_eq!(sync_mirror(&rec1, &netdisk, Duration::from_secs(60)).unwrap(), true);
        let mut rec2 = rec1.clone();
        rec2.today.total_tokens += 1; // a real usage change
        assert_eq!(sync_mirror(&rec2, &netdisk, Duration::from_secs(60)).unwrap(), true);
        let _ = fs::remove_dir_all(&netdisk);
    }

    #[test]
    fn mirror_skips_when_only_updated_at_changed() {
        let netdisk = temp_dir("throttle-stamp");
        let rec1 = record("host-a", "2026-08-25T02:00:00.000Z");
        assert_eq!(sync_mirror(&rec1, &netdisk, Duration::from_secs(60)).unwrap(), true);
        // updatedAt is scan metadata: a new scan timestamp alone is not a
        // substantive change, so a fresh mirror must not be rewritten.
        let mut rec2 = rec1.clone();
        rec2.updated_at = "2026-08-25T03:00:00.000Z".to_string();
        assert_eq!(sync_mirror(&rec2, &netdisk, Duration::from_secs(60)).unwrap(), false);
        let _ = fs::remove_dir_all(&netdisk);
    }

    #[test]
    fn mirror_writes_identical_content_when_stale() {
        let netdisk = temp_dir("throttle-stale");
        let rec = record("host-a", "2026-08-25T02:00:00.000Z");
        assert_eq!(sync_mirror(&rec, &netdisk, Duration::from_secs(60)).unwrap(), true);
        // A zero interval means "always stale": identical content still rewrites.
        assert_eq!(sync_mirror(&rec, &netdisk, Duration::ZERO).unwrap(), true);
        let _ = fs::remove_dir_all(&netdisk);
    }

    #[test]
    fn mirror_failure_keeps_local_write() {
        let data = temp_dir("mirror-fail-local");
        let netdisk = temp_dir("mirror-fail-net");
        // Make the mirror destination unusable: a plain file where a directory
        // is expected, so write_device_file's create_dir_all must fail.
        fs::write(&netdisk, "i am a file, not a directory").unwrap();
        let rec = record("host-a", "2026-08-25T02:00:00.000Z");
        let (path, outcome) = persist(&rec, &data, Some(&netdisk)).unwrap();
        assert!(matches!(outcome, MirrorOutcome::Failed(_)), "mirror failure must be an outcome, not an error: {outcome:?}");
        assert!(data.join("host-a.json").exists(), "local write must survive a mirror failure");
        assert!(path.ends_with("host-a.json"));
        let _ = fs::remove_dir_all(&data);
        let _ = fs::remove_file(&netdisk);
    }
}
