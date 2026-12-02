//! Custom per-model pricing: tokenmon's own `model-pricing.json`, merged into
//! tokscale-core's `custom-pricing.json` before every scan so the prices take
//! effect in tokscale's authoritative cost calculation.
//!
//! Semantics: a model not listed here keeps its pulled/built-in price; a
//! listed model overrides it from then on; removing the entry (or the whole
//! file) restores the pulled price. A managed snapshot under the tokenmon app
//! directory tracks which entries this tool wrote, so a removal can be
//! propagated to the shared tokscale file without touching entries the user
//! maintains by hand there.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::config::{config_root_dir, default_data_dir, resolve_dir, Config};

pub const MODEL_PRICING_FILENAME: &str = "model-pricing.json";
pub const MANAGED_FILENAME: &str = "managed-pricing.json";
pub const TOKSCALE_PRICING_FILENAME: &str = "custom-pricing.json";

/// tokenmon's pricing file: the same shape as tokscale's `custom-pricing.json`,
/// so one file's contents work for both tools.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ModelPricingFile {
    pub models: BTreeMap<String, ModelPrice>,
}

/// One model's custom prices. Field names, units (per million tokens), and
/// the 128k/200k/256k/272k tiers deliberately mirror tokscale-core's
/// `CustomModelPricing`; snake_case on the wire is the one exception to the
/// camelCase hard rule — this file is consumed by tokscale, not by the
/// device-record wire. `None` fields are omitted when serializing. At least
/// one of input/output must be present, matching tokscale's own validation.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ModelPrice {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_cost_per_million_tokens: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_cost_per_million_tokens_above_128k_tokens: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_cost_per_million_tokens_above_200k_tokens: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_cost_per_million_tokens_above_256k_tokens: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_cost_per_million_tokens_above_272k_tokens: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_cost_per_token: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_cost_per_token_above_128k_tokens: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_cost_per_token_above_200k_tokens: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_cost_per_token_above_256k_tokens: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_cost_per_token_above_272k_tokens: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_cost_per_million_tokens: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_cost_per_million_tokens_above_128k_tokens: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_cost_per_million_tokens_above_200k_tokens: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_cost_per_million_tokens_above_256k_tokens: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_cost_per_million_tokens_above_272k_tokens: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_cost_per_token: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_cost_per_token_above_128k_tokens: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_cost_per_token_above_200k_tokens: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_cost_per_token_above_256k_tokens: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_cost_per_token_above_272k_tokens: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_creation_input_token_cost_per_million_tokens: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_creation_input_token_cost_per_million_tokens_above_200k_tokens: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_creation_input_token_cost: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_creation_input_token_cost_above_200k_tokens: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_read_input_token_cost_per_million_tokens: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_read_input_token_cost_per_million_tokens_above_200k_tokens: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_read_input_token_cost_per_million_tokens_above_272k_tokens: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_read_input_token_cost: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_read_input_token_cost_above_200k_tokens: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_read_input_token_cost_above_272k_tokens: Option<f64>,
}

/// Candidate `model-pricing.json` locations, highest priority first:
/// `TOKENMON_MODEL_PRICING` (relative paths anchored at the exe dir), the
/// netdisk mirror dir when configured (shared folder: one pricing file for
/// the whole fleet), the exe dir itself (portable deployment), then the
/// tokenmon app dir.
pub fn model_pricing_paths(netdisk_dir: Option<&Path>) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Some(raw) = std::env::var_os("TOKENMON_MODEL_PRICING").filter(|v| !v.is_empty()) {
        paths.push(resolve_dir(PathBuf::from(raw), exe_dir().as_deref()));
    }
    if let Some(netdisk) = netdisk_dir {
        paths.push(netdisk.join(MODEL_PRICING_FILENAME));
    }
    if let Some(exe) = exe_dir() {
        paths.push(exe.join(MODEL_PRICING_FILENAME));
    }
    paths.push(app_root_dir().join(MODEL_PRICING_FILENAME));
    paths
}

/// First candidate that exists on disk.
pub fn active_model_pricing_path(netdisk_dir: Option<&Path>) -> Option<PathBuf> {
    model_pricing_paths(netdisk_dir)
        .into_iter()
        .find(|p| p.is_file())
}

/// Snapshot of the entries this tool has written into tokscale's pricing
/// file, kept local to each machine (never in a shared folder).
pub fn managed_snapshot_path() -> PathBuf {
    app_root_dir().join(MANAGED_FILENAME)
}

/// The `custom-pricing.json` tokscale-core reads. `TOKSCALE_CONFIG_DIR` wins
/// when set, then the same platform defaults as tokscale's
/// `paths::get_config_dir` (macOS uses `~/.config/tokscale` rather than the
/// dirs crate's Application Support).
pub fn tokscale_custom_pricing_path() -> PathBuf {
    if let Some(custom) = std::env::var_os("TOKSCALE_CONFIG_DIR").filter(|v| !v.is_empty()) {
        return PathBuf::from(custom).join(TOKSCALE_PRICING_FILENAME);
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home)
                .join(".config")
                .join("tokscale")
                .join(TOKSCALE_PRICING_FILENAME);
        }
    }
    config_root_dir()
        .join("tokscale")
        .join(TOKSCALE_PRICING_FILENAME)
}

/// Input/output cost in USD for totals without a cache/reasoning split —
/// trae snapshot rows and continue merge rows — priced from the same
/// `model-pricing.json` the rest of the counter uses. Unknown models cost
/// nothing. Tiers are ignored (those rows carry plain day sums only).
pub(crate) fn io_cost(
    model: &str,
    input: i64,
    output: i64,
    prices: Option<&HashMap<String, ModelPrice>>,
) -> f64 {
    let Some(price) = prices.and_then(|prices| prices.get(model)) else {
        return 0.0;
    };
    let input_per_m = price.input_cost_per_million_tokens.unwrap_or(0.0);
    let output_per_m = price.output_cost_per_million_tokens.unwrap_or(0.0);
    input.max(0) as f64 / 1e6 * input_per_m + output.max(0) as f64 / 1e6 * output_per_m
}

/// Cost in USD for a row that carries a real cache split. The live Antigravity
/// transcripts report `input_tokens`, `output_tokens` and `cache_read_tokens`
/// as disjoint buckets, so pricing only input/output silently drops the cached
/// share — on long cached sessions that is most of the bytes. Rows without a
/// split (trae snapshot, continue merge) keep using `io_cost`.
///
/// A model without a cache-read price is charged nothing for that bucket, the
/// same "unknown price costs zero" rule as `io_cost`. Tiers above 128k/200k are
/// ignored: these rows carry no per-request context length to key them on.
///
/// `cache_write` and `reasoning` are deliberately absent from the signature:
/// the Antigravity transcripts emit neither field (their `thinking` member is
/// chain-of-thought text, not a token count, and thinking tokens are already
/// included in `output_tokens`). Adding unused zero-valued parameters would
/// only suggest the data exists.
pub(crate) fn bucket_cost(
    model: &str,
    input: i64,
    output: i64,
    cache_read: i64,
    prices: Option<&HashMap<String, ModelPrice>>,
) -> f64 {
    let Some(price) = prices.and_then(|prices| prices.get(model)) else {
        return 0.0;
    };
    let per_m = |tokens: i64, unit: Option<f64>| tokens.max(0) as f64 / 1e6 * unit.unwrap_or(0.0);
    per_m(input, price.input_cost_per_million_tokens)
        + per_m(output, price.output_cost_per_million_tokens)
        + per_m(
            cache_read,
            price.cache_read_input_token_cost_per_million_tokens,
        )
}

fn exe_dir() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.to_path_buf()))
}

fn app_root_dir() -> PathBuf {
    default_data_dir()
        .parent()
        .expect("appdata dir has a parent")
        .to_path_buf()
}

/// Outcome of one sync pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncOutcome {
    /// No tokenmon pricing config exists and nothing was previously managed.
    NotConfigured,
    /// The target already matches; nothing was written.
    Unchanged,
    /// The tokscale pricing file and/or the managed snapshot changed.
    Written,
}

/// Syncs the active `model-pricing.json` into tokscale's `custom-pricing.json`
/// ahead of a scan. Errors are warnings to the caller — collection must
/// continue regardless (same philosophy as the netdisk mirror).
pub fn sync_to_tokscale(cfg: &Config) -> Result<SyncOutcome, String> {
    let source = active_model_pricing_path(cfg.netdisk_dir.as_deref());
    sync_between(
        source.as_deref(),
        &managed_snapshot_path(),
        &tokscale_custom_pricing_path(),
    )
}

/// Path-based sync, so tests drive the whole flow through temp dirs.
pub fn sync_between(
    source: Option<&Path>,
    snapshot_path: &Path,
    target_path: &Path,
) -> Result<SyncOutcome, String> {
    let Some(source_path) = source else {
        return clear_managed(target_path, snapshot_path);
    };
    let source_file = read_source(source_path)?;
    let snapshot = read_lenient(snapshot_path);
    let existing = read_target(target_path)?;
    let merged = merge(&source_file, &snapshot, &existing);
    if merged == existing && source_file == snapshot {
        return Ok(SyncOutcome::Unchanged);
    }
    if merged != existing {
        atomic_write(target_path, &merged)?;
    }
    if source_file != snapshot {
        atomic_write(snapshot_path, &source_file)?;
    }
    Ok(SyncOutcome::Written)
}

/// The merged file: source entries always win; entries the managed snapshot
/// recorded but the source no longer lists are dropped (the user removed them
/// — restore the pulled price); every other entry is preserved. Keys are
/// stored lowercase, matching tokscale's case-insensitive lookup, so a source
/// write can never shadow an existing entry under a differently-cased key.
fn merge(source: &ModelPricingFile, snapshot: &ModelPricingFile, existing: &ModelPricingFile) -> ModelPricingFile {
    let mut merged = existing.clone();
    for key in snapshot.models.keys() {
        if !source.models.contains_key(key) {
            merged.models.remove(key);
        }
    }
    for (key, price) in &source.models {
        merged.models.insert(key.to_lowercase(), price.clone());
    }
    merged
}

/// Source deleted entirely: drop every managed entry from the target, then
/// forget the snapshot. With no snapshot to begin with this is a no-op.
fn clear_managed(target_path: &Path, snapshot_path: &Path) -> Result<SyncOutcome, String> {
    let snapshot = read_lenient(snapshot_path);
    let existing = read_target(target_path)?;
    let mut merged = existing.clone();
    for key in snapshot.models.keys() {
        merged.models.remove(key);
    }
    let changed = merged != existing;
    if changed {
        atomic_write(target_path, &merged)?;
    }
    let had_snapshot = snapshot_path.is_file();
    if had_snapshot {
        let _ = fs::remove_file(snapshot_path);
    }
    Ok(if !had_snapshot && !changed {
        SyncOutcome::NotConfigured
    } else if changed {
        SyncOutcome::Written
    } else {
        SyncOutcome::Unchanged
    })
}

/// Reads and parses the user's source file; a missing or broken source is an
/// error the caller surfaces as a warning.
fn read_source(path: &Path) -> Result<ModelPricingFile, String> {
    let content = fs::read_to_string(path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    parse(&content, path)
}

/// Reads the tokscale target; a broken target is an error — the file is
/// left untouched rather than overwritten with only our entries.
fn read_target(path: &Path) -> Result<ModelPricingFile, String> {
    if !path.is_file() {
        return Ok(ModelPricingFile::default());
    }
    let content = fs::read_to_string(path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    parse(&content, path)
        .map_err(|e| format!("tokscale pricing file is unreadable, leaving it untouched: {e}"))
}

/// Reads the managed snapshot; missing or broken snapshots degrade to empty
/// (no managed entries to remove) instead of failing the sync.
fn read_lenient(path: &Path) -> ModelPricingFile {
    let Ok(content) = fs::read_to_string(path) else {
        return ModelPricingFile::default();
    };
    parse(&content, path).unwrap_or_default()
}

fn parse(content: &str, path: &Path) -> Result<ModelPricingFile, String> {
    let mut file: ModelPricingFile = serde_json::from_str(content)
        .map_err(|e| format!("cannot parse {}: {e}", path.display()))?;
    file.models = file
        .models
        .into_iter()
        .map(|(key, price)| (key.to_lowercase(), price))
        .collect();
    Ok(file)
}

/// tmp -> rename with 3x100ms retries, the same shape as the device-file
/// write in store.rs: a synced-folder client may transiently hold the file.
/// The `.json.tmp` suffix never matches the device filename whitelist.
fn atomic_write(path: &Path, file: &ModelPricingFile) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
    }
    let body = serde_json::to_string_pretty(file).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("json.tmp");
    let mut last_err = None;
    for attempt in 0..3 {
        match fs::write(&tmp, &body).and_then(|()| fs::rename(&tmp, path)) {
            Ok(()) => return Ok(()),
            Err(err) => {
                last_err = Some(err);
                if attempt < 2 {
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
        }
    }
    Err(format!(
        "cannot write {}: {}",
        path.display(),
        last_err.map(|e| e.to_string()).unwrap_or_default()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn price(input: f64) -> ModelPrice {
        ModelPrice {
            input_cost_per_million_tokens: Some(input),
            ..Default::default()
        }
    }

    fn file(entries: &[(&str, f64)]) -> ModelPricingFile {
        ModelPricingFile {
            models: entries
                .iter()
                .map(|(k, v)| (k.to_string(), price(*v)))
                .collect(),
        }
    }

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("tokenmon-pricing-test-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

    fn write(source_dir: &Path, file: &ModelPricingFile) -> PathBuf {
        let path = source_dir.join(MODEL_PRICING_FILENAME);
        fs::write(&path, serde_json::to_string_pretty(file).unwrap()).unwrap();
        path
    }

    fn read(path: &Path) -> ModelPricingFile {
        serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
    }

    #[test]
    fn merge_overrides_same_key_and_keeps_others() {
        let source = file(&[("gpt-x", 1.0)]);
        let snapshot = file(&[("gpt-x", 2.0)]);
        let existing = file(&[("gpt-x", 3.0), ("claude-x", 4.0)]);
        let merged = merge(&source, &snapshot, &existing);
        assert_eq!(merged.models.get("gpt-x"), Some(&price(1.0)), "source wins");
        assert_eq!(merged.models.get("claude-x"), Some(&price(4.0)), "unmanaged entry preserved");
    }

    #[test]
    fn merge_removes_snapshot_entries_dropped_from_source() {
        let source = file(&[("gpt-x", 1.0)]);
        let snapshot = file(&[("gpt-x", 1.0), ("deepseek-x", 2.0)]);
        let existing = file(&[("gpt-x", 1.0), ("deepseek-x", 2.0), ("claude-x", 4.0)]);
        let merged = merge(&source, &snapshot, &existing);
        assert!(!merged.models.contains_key("deepseek-x"), "removed entry restores pulled price");
        assert!(merged.models.contains_key("claude-x"), "unmanaged entry preserved");
    }

    #[test]
    fn merge_lowercases_source_keys() {
        let source = file(&[("GPT-X", 1.0)]);
        let merged = merge(&source, &ModelPricingFile::default(), &ModelPricingFile::default());
        assert_eq!(merged.models.get("gpt-x"), Some(&price(1.0)), "case-insensitive lookup needs lowercase keys");
    }

    #[test]
    fn first_sync_merges_unmanaged_entries_and_writes_snapshot() {
        let dir = temp_dir("first");
        let source_path = write(&dir, &file(&[("gpt-x", 1.0)]));
        let snapshot_path = dir.join(MANAGED_FILENAME);
        fs::write(dir.join(TOKSCALE_PRICING_FILENAME), serde_json::to_string_pretty(&file(&[("hand-x", 5.0)])).unwrap()).unwrap();
        let target = dir.join(TOKSCALE_PRICING_FILENAME);

        let outcome = sync_between(Some(source_path.as_path()), &snapshot_path, &target).unwrap();
        assert_eq!(outcome, SyncOutcome::Written);
        let merged = read(&target);
        assert_eq!(merged.models.get("gpt-x"), Some(&price(1.0)), "source entry present");
        assert_eq!(merged.models.get("hand-x"), Some(&price(5.0)), "hand-written entry preserved");
        assert_eq!(read(&snapshot_path).models.get("gpt-x"), Some(&price(1.0)), "snapshot records managed entry");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn unchanged_source_is_a_no_op() {
        let dir = temp_dir("unchanged");
        let source_path = write(&dir, &file(&[("gpt-x", 1.0)]));
        let snapshot_path = dir.join(MANAGED_FILENAME);
        let target = dir.join(TOKSCALE_PRICING_FILENAME);
        sync_between(Some(source_path.as_path()), &snapshot_path, &target).unwrap();
        let before = fs::read(&target).unwrap();
        let outcome = sync_between(Some(source_path.as_path()), &snapshot_path, &target).unwrap();
        assert_eq!(outcome, SyncOutcome::Unchanged);
        assert_eq!(fs::read(&target).unwrap(), before, "no rewrite when nothing changed");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn removing_an_entry_removes_it_from_target() {
        let dir = temp_dir("remove");
        let source_path = write(&dir, &file(&[("gpt-x", 1.0), ("deepseek-x", 2.0)]));
        let snapshot_path = dir.join(MANAGED_FILENAME);
        let target = dir.join(TOKSCALE_PRICING_FILENAME);
        sync_between(Some(source_path.as_path()), &snapshot_path, &target).unwrap();

        fs::write(&source_path, serde_json::to_string_pretty(&file(&[("gpt-x", 1.0)])).unwrap()).unwrap();
        let outcome = sync_between(Some(source_path.as_path()), &snapshot_path, &target).unwrap();
        assert_eq!(outcome, SyncOutcome::Written);
        let merged = read(&target);
        assert!(!merged.models.contains_key("deepseek-x"), "dropped entry restored the pulled price");
        assert_eq!(read(&snapshot_path).models.get("deepseek-x"), None, "snapshot forgets removed entry");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn deleting_source_clears_all_managed_entries() {
        let dir = temp_dir("delete-source");
        let source_path = write(&dir, &file(&[("gpt-x", 1.0)]));
        let snapshot_path = dir.join(MANAGED_FILENAME);
        let target = dir.join(TOKSCALE_PRICING_FILENAME);
        sync_between(Some(source_path.as_path()), &snapshot_path, &target).unwrap();

        // Hand-written entries stay; the managed entry goes.
        let merged = file(&[("gpt-x", 1.0), ("hand-x", 5.0)]);
        fs::write(&target, serde_json::to_string_pretty(&merged).unwrap()).unwrap();
        let outcome = sync_between(None, &snapshot_path, &target).unwrap();
        assert_eq!(outcome, SyncOutcome::Written);
        let after = read(&target);
        assert!(!after.models.contains_key("gpt-x"), "managed entry removed");
        assert_eq!(after.models.get("hand-x"), Some(&price(5.0)), "hand-written entry preserved");
        assert!(!snapshot_path.exists(), "snapshot deleted");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn no_source_and_no_snapshot_is_a_no_op() {
        let dir = temp_dir("never");
        let snapshot_path = dir.join(MANAGED_FILENAME);
        let target = dir.join(TOKSCALE_PRICING_FILENAME);
        let outcome = sync_between(None, &snapshot_path, &target).unwrap();
        assert_eq!(outcome, SyncOutcome::NotConfigured);
        assert!(!target.exists(), "no file created when there is nothing to sync");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn broken_source_fails_without_touching_target() {
        let dir = temp_dir("broken-src");
        let source_path = dir.join(MODEL_PRICING_FILENAME);
        fs::write(&source_path, "not json").unwrap();
        let snapshot_path = dir.join(MANAGED_FILENAME);
        let target = dir.join(TOKSCALE_PRICING_FILENAME);
        fs::write(&target, serde_json::to_string_pretty(&file(&[("hand-x", 5.0)])).unwrap()).unwrap();
        let before = fs::read(&target).unwrap();
        assert!(sync_between(Some(source_path.as_path()), &snapshot_path, &target).is_err());
        assert_eq!(fs::read(&target).unwrap(), before, "broken config must not disturb the target");
        assert!(!snapshot_path.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn broken_target_fails_without_overwriting() {
        let dir = temp_dir("broken-target");
        let source_path = write(&dir, &file(&[("gpt-x", 1.0)]));
        let snapshot_path = dir.join(MANAGED_FILENAME);
        let target = dir.join(TOKSCALE_PRICING_FILENAME);
        fs::write(&target, "not json").unwrap();
        let before = fs::read(&target).unwrap();
        assert!(sync_between(Some(source_path.as_path()), &snapshot_path, &target).is_err());
        assert_eq!(fs::read(&target).unwrap(), before, "a broken tokscale file is left for its owner to fix");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn sync_creates_parent_dirs_for_target() {
        let dir = temp_dir("parentdirs");
        let source_path = write(&dir, &file(&[("gpt-x", 1.0)]));
        let snapshot_path = dir.join(MANAGED_FILENAME);
        let target = dir.join("deep").join("sub").join(TOKSCALE_PRICING_FILENAME);
        sync_between(Some(source_path.as_path()), &snapshot_path, &target).unwrap();
        assert!(target.is_file(), "target dirs created on demand");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn serialization_keeps_only_present_fields() {
        let value = file(&[("gpt-x", 1.0)]);
        let json = serde_json::to_string(&value).unwrap();
        assert!(json.contains("input_cost_per_million_tokens"));
        assert!(!json.contains("output_cost_per_million_tokens"), "None fields omitted");
        assert!(!json.contains("null"));
        let key = serde_json::from_str::<ModelPricingFile>(&json).unwrap();
        assert_eq!(value, key, "roundtrip");
    }

    #[test]
    fn bucket_cost_prices_cache_read_share() {
        // 1M input × $3/M + 2M cache read × $0.15/M. Pricing only input/output
        // (the old io_cost path) would report $3.00 and drop the cache share.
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
        let cost = bucket_cost("m", 1_000_000, 0, 2_000_000, Some(&prices));
        assert!((cost - 3.3).abs() < 1e-9, "got {cost}, want 3.3");
        assert!(
            cost > io_cost("m", 1_000_000, 0, Some(&prices)),
            "cache read must add to the bill"
        );
    }

    #[test]
    fn bucket_cost_without_cache_price_charges_nothing_for_cache_read() {
        let mut prices = HashMap::new();
        prices.insert("m".to_string(), price(2.0));
        let cost = bucket_cost("m", 1_000_000, 0, 5_000_000, Some(&prices));
        assert!((cost - 2.0).abs() < 1e-9, "unpriced cache bucket costs zero");
    }

    #[test]
    fn bucket_cost_of_unknown_model_is_zero() {
        assert_eq!(bucket_cost("nope", 1_000_000, 1_000_000, 1_000_000, None), 0.0);
    }

    #[test]
    fn tokscale_path_prefers_tokscale_config_dir() {
        // Env-dependent path resolution is exercised through the explicit
        // override only (defaults depend on the caller's real environment).
        std::env::set_var("TOKSCALE_CONFIG_DIR", "C:/custom/tokscale");
        let path = tokscale_custom_pricing_path();
        assert_eq!(path, PathBuf::from("C:/custom/tokscale/custom-pricing.json"));
        std::env::remove_var("TOKSCALE_CONFIG_DIR");
    }

    #[test]
    fn source_path_candidates_are_ordered() {
        std::env::set_var("TOKENMON_MODEL_PRICING", "custom.json");
        let paths = model_pricing_paths(Some(Path::new("C:/shared")));
        std::env::remove_var("TOKENMON_MODEL_PRICING");
        assert!(paths[0].ends_with("custom.json"), "env override first, anchored at exe dir: {:?}", paths[0]);
        assert_eq!(paths[1], PathBuf::from("C:/shared/model-pricing.json"), "netdisk mirror second");
        assert!(paths[2].ends_with(MODEL_PRICING_FILENAME), "exe dir candidate: {:?}", paths[2]);
        assert!(paths[3].ends_with(MODEL_PRICING_FILENAME), "appdata candidate: {:?}", paths[3]);
    }
}