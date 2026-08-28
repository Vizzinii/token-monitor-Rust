#![cfg_attr(windows, windows_subsystem = "windows")]
//! tokenmon CLI — M1: `collect --once`; M2: `tui` (60s tick, q/r keys).

use std::process::ExitCode;

use tokenmon::config;
use tokenmon::gui;
use tokenmon::pricing;
use tokenmon::scan::collect_device_record;
use tokenmon::slint_ui;
use tokenmon::store::{self, MirrorOutcome};
use tokenmon::tui;

const DEFAULT_INTERVAL_SECS: u64 = 60;

struct Args {
    subcommand: String,
    once: bool,
    clients: Option<Vec<String>>,
    since: Option<String>,
    interval_secs: u64,
}

fn usage() -> String {
    "usage: tokenmon <gui | tui [--interval SECS] | collect --once [--clients a,b] [--since YYYY-MM-DD] | pricing>\n       (no arguments opens the GUI — handy for double-clicking the exe)\n       dev-gui: Slint GUI in development (temporary)".to_string()
}

fn parse_args(argv: &[String]) -> Result<Args, String> {
    if argv.is_empty() {
        return Err(usage());
    }
    let mut args = Args {
        subcommand: argv[0].clone(),
        once: false,
        clients: None,
        since: None,
        interval_secs: DEFAULT_INTERVAL_SECS,
    };
    let mut rest = argv[1..].iter();
    while let Some(flag) = rest.next() {
        let (key, inline_value) = match flag.split_once('=') {
            Some((k, v)) => (k, Some(v.to_string())),
            None => (flag.as_str(), None),
        };
        match key {
            "--once" => args.once = true,
            "--clients" => {
                let value = match inline_value {
                    Some(v) => v,
                    None => rest
                        .next()
                        .ok_or_else(|| "--clients requires a value".to_string())?
                        .clone(),
                };
                args.clients = Some(
                    value
                        .split(',')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect(),
                );
            }
            "--since" => {
                args.since = Some(match inline_value {
                    Some(v) => v,
                    None => rest
                        .next()
                        .ok_or_else(|| "--since requires a value".to_string())?
                        .clone(),
                });
            }
            "--interval" => {
                let value = match inline_value {
                    Some(v) => v,
                    None => rest
                        .next()
                        .ok_or_else(|| "--interval requires a value".to_string())?
                        .clone(),
                };
                let secs: u64 = value
                    .parse()
                    .map_err(|_| format!("--interval must be a number of seconds: {value}"))?;
                if secs == 0 {
                    return Err("--interval must be at least 1 second".to_string());
                }
                args.interval_secs = secs;
            }
            other => return Err(format!("unknown flag: {other}\n{}", usage())),
        }
    }
    Ok(args)
}

fn main() -> ExitCode {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    // Double-click convenience: with no arguments, open the GUI directly
    // instead of printing usage and letting the console window close in a
    // flash. On failure, wait for a key so the error stays readable.
    if argv.is_empty() {
        let args = Args {
            subcommand: "gui".to_string(),
            once: false,
            clients: None,
            since: None,
            interval_secs: DEFAULT_INTERVAL_SECS,
        };
        return run_gui(&args, true);
    }
    match parse_args(&argv) {
        Err(message) => {
            eprintln!("[tokenmon] {message}");
            ExitCode::FAILURE
        }
        Ok(args) => match args.subcommand.as_str() {
            "collect" => run_collect(&args),
            "gui" => run_gui(&args, false),
            "egui" => run_egui(&args, false),
            "tui" => run_tui(&args, false),
            "pricing" => run_pricing(),
            other => {
                eprintln!("[tokenmon] unknown subcommand: {other}\n{}", usage());
                ExitCode::FAILURE
            }
        },
    }
}

/// Reports a launch error. When the exe was double-clicked we are a GUI
/// subsystem process with no console, so Windows shows a message box; terminal
/// runs keep stderr (plus a key press on platforms that still have a console).
#[cfg(windows)]
fn report_launch_error(message: &str, double_clicked: bool) {
    if double_clicked {
        use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};
        let text: Vec<u16> = message.encode_utf16().chain(std::iter::once(0)).collect();
        let title: Vec<u16> = "tokenmon".encode_utf16().chain(std::iter::once(0)).collect();
        // SAFETY: NUL-terminated wide strings; there is no owner window when a
        // double-clicked launch fails before the GUI opens.
        unsafe {
            MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), MB_OK | MB_ICONERROR);
        }
    } else {
        eprintln!("[tokenmon] {message}");
    }
}

/// Non-Windows builds keep the original console behavior: print the error and,
/// on a double-clicked launch, wait for a key so the message stays readable.
#[cfg(not(windows))]
fn report_launch_error(message: &str, double_clicked: bool) {
    eprintln!("[tokenmon] {message}");
    if double_clicked {
        use std::io::Read;
        println!("\n[tokenmon] press Enter to exit…");
        let mut buf = [0u8; 1];
        let _ = std::io::stdin().lock().read(&mut buf);
    }
}

/// One-time startup note: which `model-pricing.json` is active, and that
/// pricing is snapshotted at process start (tokscale reads the file once per
/// process), so edits require a full exit + relaunch to take effect.
fn print_pricing_source(cfg: &config::Config) {
    match pricing::active_model_pricing_path(cfg.netdisk_dir.as_deref()) {
        Some(path) => eprintln!(
            "[tokenmon] model pricing source: {} — pricing is loaded once at process start; fully exit before relaunching to apply edits",
            path.display()
        ),
        None => eprintln!("[tokenmon] no model-pricing.json configured; custom prices off"),
    }
}

/// Named-mutex guard so a second GUI/TUI process cannot run alongside the
/// first: two instances both scan every 60s and overwrite the same device
/// file, which made pricing edits look ineffective after "reopening" the exe.
/// The kernel releases the mutex when the owner exits, so a crashed instance
/// never blocks the next launch. `collect`/`pricing` stay unguarded (they are
/// short-lived and single-shot).
#[cfg(windows)]
fn single_instance_guard() -> bool {
    use std::iter::once;
    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError};
    use windows_sys::Win32::System::Threading::CreateMutexW;

    const NAME: &str = "Local\\tokenmon-single-instance";
    let mut wide: Vec<u16> = NAME.encode_utf16().collect();
    wide.extend(once(0));
    // SAFETY: fixed ASCII name, null security attributes.
    let handle = unsafe { CreateMutexW(std::ptr::null_mut(), 0, wide.as_ptr()) };
    if handle.is_null() {
        return true; // mutex unavailable — do not block the launch
    }
    let already_running = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    if already_running {
        // SAFETY: handle came from CreateMutexW and is open for close.
        unsafe { CloseHandle(handle) };
    }
    !already_running
}

#[cfg(not(windows))]
fn single_instance_guard() -> bool {
    true
}

fn run_collect(args: &Args) -> ExitCode {
    if !args.once {
        eprintln!("[tokenmon] collect currently supports only --once (interval runs arrive with the TUI)");
        return ExitCode::FAILURE;
    }
    let cfg = config::load(args.clients.clone(), args.since.clone());
    print_pricing_source(&cfg);
    let rt = match tokio::runtime::Runtime::new() {
        Ok(rt) => rt,
        Err(err) => {
            eprintln!("[tokenmon] tokio runtime: {err}");
            return ExitCode::FAILURE;
        }
    };
    let record = match rt.block_on(collect_device_record(&cfg)) {
        Ok(record) => record,
        Err(err) => {
            eprintln!("[tokenmon] {err}");
            return ExitCode::FAILURE;
        }
    };
    let (path, mirror) = match store::persist(&record, &cfg.data_dir, cfg.netdisk_dir.as_deref()) {
        Ok(pair) => pair,
        Err(err) => {
            eprintln!("[tokenmon] could not write {}: {err}", cfg.data_dir.display());
            return ExitCode::FAILURE;
        }
    };
    match &mirror {
        MirrorOutcome::Written => {
            let target = cfg
                .netdisk_dir
                .as_ref()
                .expect("Written implies a configured netdisk dir")
                .join(format!("{}.json", record.device_id));
            println!("mirrored {}", target.display());
        }
        // Unchanged / NotConfigured are success paths; Failed logs only, the
        // local write stands (hard rule 4).
        MirrorOutcome::Failed(msg) => {
            eprintln!("[tokenmon] netdisk mirror failed (local write kept): {msg}");
        }
        _ => {}
    }

    println!(
        "device {} host={} platform={}",
        record.device_id, record.hostname, record.platform
    );
    println!(
        "windows today={} (ends {}) month={} (ends {})",
        record.period_windows.today.key,
        record.period_windows.today.ends_at,
        record.period_windows.month.key,
        record.period_windows.month.ends_at
    );
    println!(
        "today    tokens={:>12} cost=${:.6} clients={}",
        record.today.total_tokens,
        record.today.cost_usd,
        record.today.clients.len()
    );
    println!(
        "month    tokens={:>12} cost=${:.6} clients={}",
        record.month.total_tokens,
        record.month.cost_usd,
        record.month.clients.len()
    );
    println!(
        "allTime  tokens={:>12} cost=${:.6} clients={}",
        record.all_time.total_tokens,
        record.all_time.cost_usd,
        record.all_time.clients.len()
    );
    println!("written {}", path.display());
    ExitCode::SUCCESS
}

/// Read-only view of the custom pricing setup: which config file is in
/// effect, what it contains, and where it lands in tokscale's pricing file.
fn run_pricing() -> ExitCode {
    let cfg = config::load(None, None);
    let active = pricing::active_model_pricing_path(cfg.netdisk_dir.as_deref());
    println!("[tokenmon] model-pricing.json candidates:");
    for path in pricing::model_pricing_paths(cfg.netdisk_dir.as_deref()) {
        let marker = if path.is_file() { "present" } else { "missing" };
        println!("  {:<7} {}", marker, path.display());
    }
    match &active {
        Some(path) => {
            println!("\ntokenmon pricing config (effective): {}", path.display());
            match std::fs::read_to_string(path) {
                Ok(content) => println!("{}", content),
                Err(err) => println!("  <unreadable: {}>", err),
            }
        }
        None => {
            println!("\nno tokenmon pricing config — every model keeps its pulled/built-in price");
        }
    }
    let snapshot = pricing::managed_snapshot_path();
    println!(
        "\nmanaged snapshot (entries this tool wrote): {} ({})",
        snapshot.display(),
        if snapshot.exists() { "present" } else { "absent" }
    );
    let target = pricing::tokscale_custom_pricing_path();
    println!(
        "tokscale custom pricing file: {} ({})",
        target.display(),
        if target.is_file() { "present" } else { "missing" }
    );
    if target.is_file() {
        match std::fs::read_to_string(&target) {
            Ok(content) => println!("{}", content),
            Err(err) => println!("  <unreadable: {}>", err),
        }
    }
    println!("\nmodel-pricing.json entries override the pulled price for those models;");
    println!("removing an entry (or the file) restores the pulled price. A scan applies");
    println!("the change; the TUI re-reads pricing at process start, so restart it.");
    ExitCode::SUCCESS
}

/// Default GUI: the Slint frontend (double-click and `gui` both land here).
fn run_gui(args: &Args, double_clicked: bool) -> ExitCode {
    if !single_instance_guard() {
        report_launch_error(
            "another tokenmon instance is already running; this launch exits (see the existing window)",
            double_clicked,
        );
        return ExitCode::SUCCESS;
    }
    let cfg = config::load(args.clients.clone(), args.since.clone());
    print_pricing_source(&cfg);
    match slint_ui::run(cfg, args.interval_secs) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            report_launch_error(&message, double_clicked);
            ExitCode::FAILURE
        }
    }
}

/// Legacy eframe frontend, kept as a hidden fallback (`tokenmon egui`).
fn run_egui(args: &Args, double_clicked: bool) -> ExitCode {
    if !single_instance_guard() {
        report_launch_error(
            "another tokenmon instance is already running; this launch exits (see the existing window)",
            double_clicked,
        );
        return ExitCode::SUCCESS;
    }
    let cfg = config::load(args.clients.clone(), args.since.clone());
    print_pricing_source(&cfg);
    match gui::run_egui_gui(cfg, args.interval_secs) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            report_launch_error(&message, double_clicked);
            ExitCode::FAILURE
        }
    }
}

fn run_tui(args: &Args, double_clicked: bool) -> ExitCode {
    if !single_instance_guard() {
        report_launch_error(
            "another tokenmon instance is already running; this launch exits (see the existing window)",
            double_clicked,
        );
        return ExitCode::SUCCESS;
    }
    let cfg = config::load(args.clients.clone(), args.since.clone());
    print_pricing_source(&cfg);
    match tui::run(cfg, args.interval_secs) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            report_launch_error(&message, double_clicked);
            ExitCode::FAILURE
        }
    }
}
