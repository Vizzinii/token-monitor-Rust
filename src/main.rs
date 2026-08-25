//! tokenmon CLI — M1: `collect --once`; M2: `tui` (60s tick, q/r keys).

use std::process::ExitCode;

use tokenmon::config;
use tokenmon::gui;
use tokenmon::pricing;
use tokenmon::scan::collect_device_record;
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
    "usage: tokenmon <gui | tui [--interval SECS] | collect --once [--clients a,b] [--since YYYY-MM-DD] | pricing>\n       (no arguments opens the GUI — handy for double-clicking the exe)".to_string()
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
            "tui" => run_tui(&args, false),
            "pricing" => run_pricing(),
            other => {
                eprintln!("[tokenmon] unknown subcommand: {other}\n{}", usage());
                ExitCode::FAILURE
            }
        },
    }
}

/// Waits for a key press when the process was launched by double-clicking the
/// exe (a console window closes as soon as the process exits). Reading stdin
/// returns immediately on EOF, so piped/scripted runs never hang.
fn pause_for_user() {
    use std::io::Read;
    println!("\n[tokenmon] press Enter to exit…");
    let mut buf = [0u8; 1];
    let _ = std::io::stdin().lock().read(&mut buf);
}

fn run_collect(args: &Args) -> ExitCode {
    if !args.once {
        eprintln!("[tokenmon] collect currently supports only --once (interval runs arrive with the TUI)");
        return ExitCode::FAILURE;
    }
    let cfg = config::load(args.clients.clone(), args.since.clone());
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

fn run_gui(args: &Args, pause_on_error: bool) -> ExitCode {
    let cfg = config::load(args.clients.clone(), args.since.clone());
    match gui::run(cfg, args.interval_secs) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("[tokenmon] {message}");
            if pause_on_error {
                pause_for_user();
            }
            ExitCode::FAILURE
        }
    }
}

fn run_tui(args: &Args, pause_on_error: bool) -> ExitCode {
    let cfg = config::load(args.clients.clone(), args.since.clone());
    match tui::run(cfg, args.interval_secs) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("[tokenmon] {message}");
            if pause_on_error {
                pause_for_user();
            }
            ExitCode::FAILURE
        }
    }
}
