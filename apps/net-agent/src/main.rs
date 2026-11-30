//! net-agent: collect this machine's hardware facts and the cafe's NBMS seats.

mod detect;
mod hardware;
mod http;
mod json;
mod sys;

use std::process::ExitCode;
use std::time::{Duration, Instant};

const DEFAULT_CIDR: &str = "192.168.1";
const DEFAULT_TIMEOUT_MS: u64 = 300;
const DEFAULT_INTERVAL_SECS: u64 = 30;

const USAGE: &str = "\
net-agent - cafe machine collector (hardware + NBMS seats)

USAGE:
  net-agent hardware [--json <path>]
  net-agent detect   [--cidr 192.168.1] [--json <path>] [--timeout-ms 300]
  net-agent report   [--json <path>]
  net-agent push     [--url <https://host/path>] [--interval-secs 30]
                     [--cidr 192.168.1] [--timeout-ms 300] [--once]
  net-agent --help | -h

COMMANDS:
  hardware  computer name, primary MAC, OS, CPU, RAM, fixed disks, uptime, diskless marker
  detect    scan a /24 for NBMS clients (ports 9926, 5800, 16800)
  report    hardware + detect in one JSON object
  push      POST {\"at\":<unix>,\"report\":...} to --url (or NET_AGENT_URL) every
            --interval-secs; --once sends one tick and exits 1 when it failed

Output is a one-line summary; the JSON is written only with --json.
";

#[derive(Debug, PartialEq)]
enum Command {
    Hardware { json: Option<String> },
    Detect { cidr: String, json: Option<String>, timeout_ms: u64 },
    Report { json: Option<String> },
    Push {
        url: Option<String>,
        interval_secs: u64,
        cidr: String,
        timeout_ms: u64,
        once: bool,
    },
    Help,
}

fn value(args: &[String], i: &mut usize, flag: &str) -> Result<String, String> {
    let next = args.get(*i + 1).ok_or_else(|| format!("{flag} needs a value"))?;
    *i += 1;
    Ok(next.clone())
}

fn parse(args: &[String]) -> Result<Command, String> {
    let first = args.first().ok_or("missing command (try --help)")?;
    if matches!(first.as_str(), "--help" | "-h" | "help") {
        return Ok(Command::Help);
    }
    let scans = matches!(first.as_str(), "detect" | "push");
    let mut json = None;
    let mut cidr = DEFAULT_CIDR.to_string();
    let mut timeout_ms = DEFAULT_TIMEOUT_MS;
    let mut url = None;
    let mut interval_secs = DEFAULT_INTERVAL_SECS;
    let mut once = false;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--json" => json = Some(value(args, &mut i, "--json")?),
            "--cidr" if scans => cidr = value(args, &mut i, "--cidr")?,
            "--timeout-ms" if scans => {
                let raw = value(args, &mut i, "--timeout-ms")?;
                timeout_ms = raw
                    .parse()
                    .map_err(|_| format!("--timeout-ms needs a number, got {raw:?}"))?;
            }
            "--url" if first == "push" => url = Some(value(args, &mut i, "--url")?),
            "--interval-secs" if first == "push" => {
                let raw = value(args, &mut i, "--interval-secs")?;
                interval_secs = raw
                    .parse()
                    .map_err(|_| format!("--interval-secs needs a number, got {raw:?}"))?;
                if interval_secs == 0 {
                    return Err("--interval-secs must be at least 1".to_string());
                }
            }
            "--once" if first == "push" => once = true,
            other => return Err(format!("unknown flag {other:?}")),
        }
        i += 1;
    }
    match first.as_str() {
        "hardware" => Ok(Command::Hardware { json }),
        "detect" => Ok(Command::Detect { cidr, json, timeout_ms }),
        "report" => Ok(Command::Report { json }),
        "push" => Ok(Command::Push { url, interval_secs, cidr, timeout_ms, once }),
        other => Err(format!("unknown command {other:?}")),
    }
}

/// The report body `report` writes and `push` sends.
fn report_body(hw: &hardware::Hardware, scanned: usize, hosts: &[detect::Host]) -> String {
    format!(
        "{{\"hardware\":{},\"detect\":{}}}",
        hw.to_json(),
        detect::to_json(scanned, hosts)
    )
}

/// One heartbeat: collect, envelope, POST. Returns the line to print.
fn push_tick(url: &str, cidr: &str, timeout_ms: u64) -> Result<String, String> {
    let hw = hardware::collect();
    let (scanned, hosts) = detect::scan(cidr, timeout_ms)?;
    let at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let body = format!(
        "{{\"at\":{at},\"report\":{}}}",
        report_body(&hw, scanned, &hosts)
    );
    let started = Instant::now();
    let status = http::post_json(url, &body)?;
    Ok(format!(
        "push {url}: HTTP {status} in {:.1}s",
        started.elapsed().as_secs_f64()
    ))
}

fn write_json(path: &str, body: &str) -> Result<(), String> {
    std::fs::write(path, format!("{body}\n")).map_err(|e| format!("write {path}: {e}"))
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let command = match parse(&args) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("net-agent: {e}");
            eprint!("{USAGE}");
            return ExitCode::from(2);
        }
    };

    let result = match command {
        Command::Help => {
            print!("{USAGE}");
            Ok(())
        }
        Command::Hardware { json } => {
            let hw = hardware::collect();
            println!("{}", hw.summary());
            match json {
                Some(path) => write_json(&path, &hw.to_json()),
                None => Ok(()),
            }
        }
        Command::Detect { cidr, json, timeout_ms } => {
            let started = Instant::now();
            detect::scan(&cidr, timeout_ms).and_then(|(scanned, hosts)| {
                println!(
                    "{}",
                    detect::summary(&cidr, scanned, hosts.len(), started.elapsed())
                );
                match json {
                    Some(path) => write_json(&path, &detect::to_json(scanned, &hosts)),
                    None => Ok(()),
                }
            })
        }
        Command::Report { json } => {
            let hw = hardware::collect();
            println!("{}", hw.summary());
            let started = Instant::now();
            detect::scan(DEFAULT_CIDR, DEFAULT_TIMEOUT_MS).and_then(|(scanned, hosts)| {
                println!(
                    "{}",
                    detect::summary(DEFAULT_CIDR, scanned, hosts.len(), started.elapsed())
                );
                match json {
                    Some(path) => write_json(&path, &report_body(&hw, scanned, &hosts)),
                    None => Ok(()),
                }
            })
        }
        Command::Push { url, interval_secs, cidr, timeout_ms, once } => {
            let url = match url.or_else(|| std::env::var("NET_AGENT_URL").ok()) {
                Some(url) => url,
                None => {
                    eprintln!("net-agent: push needs --url <http(s)://host/path> or NET_AGENT_URL");
                    eprint!("{USAGE}");
                    return ExitCode::from(2);
                }
            };
            loop {
                let outcome = push_tick(&url, &cidr, timeout_ms);
                match &outcome {
                    Ok(line) => println!("{line}"),
                    Err(e) => eprintln!("net-agent: push failed: {e}"),
                }
                if once {
                    return match outcome {
                        Ok(_) => ExitCode::SUCCESS,
                        Err(_) => ExitCode::FAILURE,
                    };
                }
                std::thread::sleep(Duration::from_secs(interval_secs));
            }
        }
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("net-agent: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(raw: &[&str]) -> Vec<String> {
        raw.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn parses_commands_and_flags() {
        assert_eq!(
            parse(&args(&["hardware", "--json", "hw.json"])),
            Ok(Command::Hardware { json: Some("hw.json".into()) })
        );
        assert_eq!(parse(&args(&["hardware"])), Ok(Command::Hardware { json: None }));
        assert_eq!(
            parse(&args(&["detect", "--cidr", "10.0.0", "--timeout-ms", "50"])),
            Ok(Command::Detect {
                cidr: "10.0.0".into(),
                json: None,
                timeout_ms: 50
            })
        );
        assert_eq!(parse(&args(&["-h"])), Ok(Command::Help));
    }

    #[test]
    fn rejects_unknown_flags_and_commands() {
        assert!(parse(&args(&["detect", "--bogus"])).is_err());
        assert!(parse(&args(&["hardware", "--json"])).is_err());
        assert!(parse(&args(&["frobnicate"])).is_err());
        assert!(parse(&[]).is_err());
    }

    #[test]
    fn parses_push_and_rejects_zero_interval() {
        assert_eq!(
            parse(&args(&["push", "--url", "http://cafe.local/hb", "--interval-secs", "60", "--once"])),
            Ok(Command::Push {
                url: Some("http://cafe.local/hb".into()),
                interval_secs: 60,
                cidr: DEFAULT_CIDR.into(),
                timeout_ms: DEFAULT_TIMEOUT_MS,
                once: true
            })
        );
        assert!(parse(&args(&["push", "--interval-secs", "0"])).is_err());
        assert!(parse(&args(&["report", "--cidr", "10.0.0"])).is_err());
        assert!(parse(&args(&["detect", "--once"])).is_err());
    }
}
