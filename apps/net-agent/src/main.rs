//! net-agent: collect this machine's hardware facts and the cafe's NBMS seats.

mod detect;
mod hardware;
mod json;
mod sys;

use std::process::ExitCode;
use std::time::Instant;

const DEFAULT_CIDR: &str = "192.168.1";
const DEFAULT_TIMEOUT_MS: u64 = 300;

const USAGE: &str = "\
net-agent - cafe machine collector (hardware + NBMS seats)

USAGE:
  net-agent hardware [--json <path>]
  net-agent detect   [--cidr 192.168.1] [--json <path>] [--timeout-ms 300]
  net-agent report   [--json <path>]
  net-agent --help | -h

COMMANDS:
  hardware  computer name, primary MAC, OS, CPU, RAM, fixed disks, uptime, diskless marker
  detect    scan a /24 for NBMS clients (ports 9926, 5800, 16800)
  report    hardware + detect in one JSON object

Output is a one-line summary; the JSON is written only with --json.
";

#[derive(Debug, PartialEq)]
enum Command {
    Hardware { json: Option<String> },
    Detect { cidr: String, json: Option<String>, timeout_ms: u64 },
    Report { json: Option<String> },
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
    let mut json = None;
    let mut cidr = DEFAULT_CIDR.to_string();
    let mut timeout_ms = DEFAULT_TIMEOUT_MS;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--json" => json = Some(value(args, &mut i, "--json")?),
            "--cidr" if first == "detect" => cidr = value(args, &mut i, "--cidr")?,
            "--timeout-ms" if first == "detect" => {
                let raw = value(args, &mut i, "--timeout-ms")?;
                timeout_ms = raw
                    .parse()
                    .map_err(|_| format!("--timeout-ms needs a number, got {raw:?}"))?;
            }
            other => return Err(format!("unknown flag {other:?}")),
        }
        i += 1;
    }
    match first.as_str() {
        "hardware" => Ok(Command::Hardware { json }),
        "detect" => Ok(Command::Detect { cidr, json, timeout_ms }),
        "report" => Ok(Command::Report { json }),
        other => Err(format!("unknown command {other:?}")),
    }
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
                let body = format!(
                    "{{\"hardware\":{},\"detect\":{}}}",
                    hw.to_json(),
                    detect::to_json(scanned, &hosts)
                );
                match json {
                    Some(path) => write_json(&path, &body),
                    None => Ok(()),
                }
            })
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
}
