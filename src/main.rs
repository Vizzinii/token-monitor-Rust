//! tokenmon CLI — M1: `collect --once` writes one device record per host.

use std::process::ExitCode;

use tokenmon::config;
use tokenmon::scan::collect_device_record;
use tokenmon::store::write_device_file;

struct Args {
    subcommand: String,
    once: bool,
    clients: Option<Vec<String>>,
    since: Option<String>,
}

fn usage() -> String {
    "usage: tokenmon collect --once [--clients a,b] [--since YYYY-MM-DD]".to_string()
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
            other => return Err(format!("unknown flag: {other}\n{}", usage())),
        }
    }
    Ok(args)
}

#[tokio::main]
async fn main() -> ExitCode {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    match run(argv).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("[tokenmon] {message}");
            ExitCode::FAILURE
        }
    }
}

async fn run(argv: Vec<String>) -> Result<(), String> {
    let args = parse_args(&argv)?;
    if args.subcommand != "collect" {
        return Err(usage());
    }
    if !args.once {
        return Err("collect currently supports only --once (interval runs arrive in M2)".to_string());
    }

    let cfg = config::load(args.clients.clone(), args.since.clone());
    let record = collect_device_record(&cfg).await?;
    let path = write_device_file(&record, &cfg.data_dir)
        .map_err(|e| format!("could not write {}: {e}", cfg.data_dir.display()))?;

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
    Ok(())
}
