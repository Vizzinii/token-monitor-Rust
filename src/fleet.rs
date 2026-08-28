//! Framework-agnostic scan pipeline shared by every frontend (TUI, egui GUI,
//! Slint GUI): scan → persist → read both dirs (local + netdisk mirror) →
//! aggregate. Extracted verbatim from the egui GUI so the status texts and
//! failure semantics stay identical across frontends.

use crate::aggregate::{aggregate_records, Aggregate};
use crate::config::Config;
use crate::scan::collect_device_record;
use crate::store;

/// Structured status of one finished pass. `text` is the shared human-readable
/// line (identical wording across frontends); `store_ok` and `mirror` carry
/// the facts separately so frontends can render state honestly instead of
/// grepping keywords out of `text` (P1-9: "已更新 … · 镜像失败" contains both
/// markers and turned green under substring matching).
#[derive(Debug)]
pub struct PassStatus {
    pub text: String,
    /// Whether the local `devices/*.json` write landed; false means the
    /// aggregate is read-back only and the main status level is an error.
    pub store_ok: bool,
    /// Mirror outcome as the store enum (incl. `NotConfigured`). On a failed
    /// local write this stays `NotConfigured` — mirroring never started.
    pub mirror: store::MirrorOutcome,
}

/// One finished scan pass: the aggregate to render plus a structured status,
/// or the failure text (the previous aggregate stays on screen).
pub type ScanPayload = Result<(Aggregate, PassStatus), String>;

/// One scan pass on a worker thread: scan, persist, read both dirs (local +
/// mirror), aggregate. Mirrors the TUI's refresh semantics: a scan failure
/// keeps the previous aggregate and surfaces in the status line.
pub fn scan_pass(cfg: &Config) -> ScanPayload {
    let rt = match tokio::runtime::Runtime::new() {
        Ok(rt) => rt,
        Err(err) => return Err(format!("tokio 运行时: {err}")),
    };
    let record = match rt.block_on(collect_device_record(cfg)) {
        Ok(record) => record,
        Err(err) => return Err(format!("扫描失败: {err}")),
    };
    let now_text = chrono::Local::now().format("%H:%M:%S").to_string();
    let (text, store_ok, mirror) =
        match store::persist(&record, &cfg.data_dir, cfg.netdisk_dir.as_deref()) {
            Ok((_, store::MirrorOutcome::Written)) => {
                (format!("已更新 {now_text} · 已镜像"), true, store::MirrorOutcome::Written)
            }
            Ok((_, store::MirrorOutcome::Failed(msg))) => (
                format!("已更新 {now_text} · 镜像失败: {msg}"),
                true,
                store::MirrorOutcome::Failed(msg),
            ),
            Ok((_, out)) => (format!("已更新 {now_text}"), true, out),
            Err(err) => (
                format!("扫描成功，写入失败: {err}"),
                false,
                store::MirrorOutcome::NotConfigured,
            ),
        };
    let mut dirs: Vec<&std::path::Path> = vec![cfg.data_dir.as_path()];
    if let Some(netdisk) = cfg.netdisk_dir.as_deref() {
        dirs.push(netdisk);
    }
    let records = store::read_device_files_from(&dirs);
    let aggregate = aggregate_records(&records, chrono::Utc::now().timestamp_millis());
    Ok((aggregate, PassStatus {
        text,
        store_ok,
        mirror,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs a real scan pass into a fresh temp dir (the same pipeline
    /// `collect --once` drives, so on a machine with any client data it
    /// succeeds; the temp data dir means the test never touches live files).
    fn scan_into_temp_dir(netdisk: Option<std::path::PathBuf>) -> (Config, ScanPayload) {
        let dir = std::env::temp_dir().join(format!("tokenmon-fleet-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let cfg = Config {
            data_dir: dir,
            netdisk_dir: netdisk,
            ..Default::default()
        };
        let payload = scan_pass(&cfg);
        (cfg, payload)
    }

    #[test]
    fn success_path_reports_updated_status() {
        let (cfg, payload) = scan_into_temp_dir(None);
        let (aggregate, status) = payload.expect("scan succeeds on this machine");
        assert!(status.text.contains("已更新"), "status was: {}", status.text);
        assert!(status.store_ok);
        assert!(!aggregate.devices.is_empty(), "the scanning device shows up");
        assert!(cfg.data_dir.join("desktop.json").exists() || cfg
            .data_dir
            .read_dir()
            .map(|mut it| it.next().is_some())
            .unwrap_or(false));
        let _ = std::fs::remove_dir_all(&cfg.data_dir);
    }

    #[test]
    fn data_dir_as_regular_file_reports_write_failure_without_half_state() {
        // A regular file where the data dir should be makes store::persist
        // fail; the pass still returns an aggregate (read-back of the mirror
        // dirs finds nothing) but the status must say the write failed.
        let file = std::env::temp_dir().join(format!("tokenmon-fleet-file-{}", std::process::id()));
        std::fs::write(&file, "not a directory").unwrap();
        let cfg = Config {
            data_dir: file.clone(),
            netdisk_dir: None,
            ..Default::default()
        };
        let payload = scan_pass(&cfg);
        // The scan itself succeeded (Err here would mean the tokscale scan
        // failed, which is environment-dependent and not what we assert).
        match payload {
            Ok((aggregate, status)) => {
                assert!(!status.store_ok, "status was: {}", status.text);
                assert!(status.text.contains("写入失败"), "status was: {}", status.text);
                assert!(aggregate.devices.is_empty(), "no half-finished state");
            }
            Err(err) => {
                assert!(err.contains("扫描失败") || err.contains("tokio"), "err was: {err}");
            }
        }
        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn netdisk_as_regular_file_reports_mirror_failure_but_aggregates() {
        // write_device_file create_dir_all's the netdisk dir, so a merely
        // missing dir would just be created. Pointing netdisk at a regular
        // file is the real mirror-failure path: the mirror write fails, the
        // local write stands, and the aggregate is still generated.
        let netdisk_file = std::env::temp_dir()
            .join(format!("tokenmon-fleet-netdisk-file-{}", std::process::id()));
        std::fs::write(&netdisk_file, "occupied").unwrap();
        let (cfg, payload) = scan_into_temp_dir(Some(netdisk_file.clone()));
        let (aggregate, status) = payload.expect("scan succeeds on this machine");
        assert!(status.text.contains("镜像失败"), "status was: {}", status.text);
        assert!(matches!(status.mirror, store::MirrorOutcome::Failed(_)));
        assert!(!aggregate.devices.is_empty(), "aggregate still generated");
        let _ = std::fs::remove_dir_all(&cfg.data_dir);
        let _ = std::fs::remove_file(&netdisk_file);
    }
}