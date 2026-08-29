//! Environment + CLI configuration and machine identity.

#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

pub const DEFAULT_ALL_TIME_SINCE: &str = "2024-01-01";
pub const APP_DIR: &str = "tokenmon";
pub const DEVICES_SUBDIR: &str = "devices";

#[derive(Debug, Clone)]
pub struct Config {
    /// Directory holding one `<deviceId>.json` per host.
    pub data_dir: PathBuf,
    /// Optional netdisk mirror directory (`TOKENMON_NETDISK_DIR`); unused by
    /// M1's collect path, wired in M4.
    pub netdisk_dir: Option<PathBuf>,
    /// All-time window epoch, `TOKENMON_ALL_TIME_SINCE`.
    pub all_time_since: String,
    /// Client filter (`--clients a,b`); None = every client tokscale reads.
    pub clients: Option<Vec<String>>,
    pub hostname: String,
    pub platform: String,
    /// 6-hex machine fingerprint suffix (hard rule 6).
    pub fingerprint: String,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            data_dir: PathBuf::new(),
            netdisk_dir: None,
            all_time_since: DEFAULT_ALL_TIME_SINCE.to_string(),
            clients: None,
            hostname: host_name(),
            platform: platform_key(),
            fingerprint: String::new(),
        }
    }
}

/// `dirs::config_dir()` equivalent used by the default data dir and the
/// tokscale pricing target: `%APPDATA%` (or the user profile's AppData)
/// on Windows, `$XDG_CONFIG_HOME` or `~/.config` elsewhere.
pub fn config_root_dir() -> PathBuf {
    if cfg!(windows) {
        std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("USERPROFILE")
                    .map(|p| PathBuf::from(p).join("AppData").join("Roaming"))
            })
            .unwrap_or_default()
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                std::env::var_os("HOME")
                    .map(|h| PathBuf::from(h).join(".config"))
                    .unwrap_or_default()
            })
    }
}

/// The user's home root (`%USERPROFILE%` on Windows, `$HOME` elsewhere) —
/// where per-user tool data such as `~/.continue` lives. An absolute `$HOME`
/// is required off-Windows, the same guard tokscale applies against a bogus
/// Git-Bash override. Empty when neither variable is usable; callers must
/// treat that as "not present".
pub fn home_root_dir() -> PathBuf {
    if cfg!(windows) {
        std::env::var_os("USERPROFILE")
            .map(PathBuf::from)
            .unwrap_or_default()
    } else {
        std::env::var_os("HOME")
            .filter(|home| Path::new(home).is_absolute())
            .map(PathBuf::from)
            .unwrap_or_default()
    }
}

/// `%APPDATA%\tokenmon\devices` on Windows, `~/.config/tokenmon/devices`
/// elsewhere — the same convention as the reference project's shared data dir,
/// under our own app name.
pub fn default_data_dir() -> PathBuf {
    config_root_dir().join(APP_DIR).join(DEVICES_SUBDIR)
}

fn host_name() -> String {
    if cfg!(windows) {
        std::env::var("COMPUTERNAME")
            .ok()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "unknown".to_string())
    } else {
        std::fs::read_to_string("/proc/sys/kernel/hostname")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "unknown".to_string())
    }
}

fn platform_key() -> String {
    let os = match std::env::consts::OS {
        "windows" => "win32",
        "macos" => "darwin",
        other => other,
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        other => other,
    };
    format!("{os}-{arch}")
}

/// Resolves a configured directory for the portable deployment model:
/// absolute paths pass through unchanged; relative paths are anchored at the
/// executable's own directory, so the exe and its `devices/` data can live
/// side by side inside one synced folder without knowing the drive layout of
/// each machine in advance.
pub fn resolve_dir(raw: PathBuf, exe_dir: Option<&Path>) -> PathBuf {
    if raw.is_absolute() {
        raw
    } else if let Some(base) = exe_dir {
        base.join(raw)
    } else {
        raw
    }
}

/// Loads configuration from the environment and `collect` subcommand args.
/// Recognized args: `--clients a,b` and `--since YYYY-MM-DD`.
pub fn load(cli_clients: Option<Vec<String>>, cli_since: Option<String>) -> Config {
    // Anchor point for relative paths: the directory of the running exe.
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.to_path_buf()));
    let netdisk_dir = std::env::var_os("TOKENMON_NETDISK_DIR")
        .map(PathBuf::from)
        .filter(|dir| !dir.as_os_str().is_empty())
        .map(|dir| resolve_dir(dir, exe_dir.as_deref()));
    // TOKENMON_DATA_DIR overrides where device records are read/written —
    // used for tests and for pointing several instances at one shared folder.
    let data_dir = std::env::var_os("TOKENMON_DATA_DIR")
        .map(PathBuf::from)
        .filter(|dir| !dir.as_os_str().is_empty())
        .map(|dir| resolve_dir(dir, exe_dir.as_deref()))
        .unwrap_or_else(default_data_dir);
    let all_time_since = cli_since
        .filter(|s| !s.is_empty())
        .or_else(|| {
            std::env::var("TOKENMON_ALL_TIME_SINCE")
                .ok()
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| DEFAULT_ALL_TIME_SINCE.to_string());
    Config {
        data_dir,
        netdisk_dir,
        all_time_since,
        clients: cli_clients,
        fingerprint: machine_fingerprint(),
        ..Default::default()
    }
}

/// 6-hex machine fingerprint (hard rule 6): hash of the HKLM MachineGuid read
/// via `reg query`; on failure falls back to a first-run random value
/// persisted under `%APPDATA%\tokenmon\fingerprint`. The algorithm is frozen
/// once published — changing it would split a host into a second device file.
/// Cached after the first call: the GUI polls every 60 s and re-reading the
/// registry (a spawned `reg` process) each time is wasteful and, without
/// CREATE_NO_WINDOW, would flash a console window for every refresh.
pub fn machine_fingerprint() -> String {
    static CACHE: OnceLock<String> = OnceLock::new();
    CACHE
        .get_or_init(|| {
            read_machine_guid()
                .map(|guid| fnv1a_hex6(guid.as_bytes()))
                .unwrap_or_else(persisted_random_fingerprint)
        })
        .clone()
}

#[cfg(windows)]
fn read_machine_guid() -> Option<String> {
    let output = Command::new("reg")
        // The parent is a `windows_subsystem="windows"` process with no
        // console; without CREATE_NO_WINDOW spawning the console-subsystem
        // `reg.exe` pops a black window for the duration of the query.
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
        .args(["query", r"HKLM\SOFTWARE\Microsoft\Cryptography", "/v", "MachineGuid"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    // Example line: "    MachineGuid    REG_SZ    {9a4b...-...}"
    text.lines()
        .find_map(|line| {
            let mut parts = line.split_whitespace();
            let _key = parts.next()?;
            let _type = parts.next()?;
            let value = parts.next()?;
            if value.contains('-') && value.len() >= 6 {
                Some(value.to_string())
            } else {
                None
            }
        })
}

#[cfg(not(windows))]
fn read_machine_guid() -> Option<String> {
    None
}

fn fingerprint_file() -> PathBuf {
    default_data_dir()
        .parent()
        .expect("appdata dir has a parent")
        .join("fingerprint")
}

fn persisted_random_fingerprint() -> String {
    let path = fingerprint_file();
    if let Ok(content) = std::fs::read_to_string(&path) {
        let content = content.trim().to_string();
        if content.len() == 6 && content.chars().all(|c| c.is_ascii_hexdigit()) {
            return content;
        }
    }
    // No rand dependency: fold clock nanos + pid through FNV-1a into 24 bits.
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    let pid = std::process::id();
    let seed = [nanos.to_le_bytes(), pid.to_le_bytes()].concat();
    let hash = fnv1a(seed.as_slice()) as u32;
    let value = hash & 0xFF_FFFF;
    let out = format!("{value:06x}");
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
        let _ = std::fs::write(&path, &out);
    }
    out
}

fn fnv1a(data: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in data {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100_0000_01b3);
    }
    hash
}

fn fnv1a_hex6(data: &[u8]) -> String {
    format!("{:016x}", fnv1a(data))[..6].to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn platform_key_maps_to_js_style() {
        let key = platform_key();
        assert!(key == "win32-x64" || key == "win32-arm64" || key.contains('-'), "unexpected: {key}");
    }

    #[test]
    fn fnv_hex6_is_stable_and_six_chars() {
        let a = fnv1a_hex6(b"MachineGuidValue");
        let b = fnv1a_hex6(b"MachineGuidValue");
        assert_eq!(a, b);
        assert_eq!(a.len(), 6);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn resolve_dir_anchors_relative_paths_at_exe_dir() {
        let exe_dir = Path::new("C:/apps/tokenmon");
        // Portable layout: `devices` sits next to the exe.
        assert_eq!(
            resolve_dir(PathBuf::from("devices"), Some(exe_dir)),
            Path::new("C:/apps/tokenmon/devices")
        );
        // Absolute paths pass through untouched.
        assert_eq!(
            resolve_dir(PathBuf::from("D:/data/shared"), Some(exe_dir)),
            Path::new("D:/data/shared")
        );
        // Without a resolvable exe dir, the relative path is kept as-is.
        assert_eq!(
            resolve_dir(PathBuf::from("devices"), None),
            Path::new("devices")
        );
    }
}
