//! Dependency-free execution engine for future native installs: a DAG of steps
//! with bounded parallelism, dependency skips and per-resource locks.
//!
//! `install.rs` is the native `skoopub install` (the port of
//! `core/setup/flow.ps1`), `inline.rs` the steps that still have no native
//! command; `plan.rs` is pure and `runner.rs` uses only `std::thread` and
//! channels.

mod inline;
mod install;
mod plan;
mod runner;

pub use install::install;
pub use plan::{Plan, Step, StepOutcome, StepRun};
pub use runner::{run_plan, RunReport};

use std::process::ExitCode;

const ENGINE_HELP: &str = "\
skoopub engine - DAG scheduler with dependency and resource locks

Usage:
  skoopub engine --help

The engine is a library: build a Plan with add_step and execute it with
run_plan(plan, parallelism). A failure in the core-terminal phase aborts the
run; later phase failures are reported and unrelated steps keep running. Steps
sharing a resource key never run at the same time.";

/// `--help` only; callers build plans in Rust. Bad usage becomes exit code 2
/// through the CLI crate.
pub fn run(args: &[String]) -> Result<ExitCode, String> {
    match args.first().map(String::as_str) {
        None | Some("-h" | "--help") => {
            println!("{ENGINE_HELP}");
            Ok(ExitCode::SUCCESS)
        }
        Some(other) => Err(format!(
            "unknown `skoopub engine` argument `{other}` (try `skoopub engine --help`)"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn help_and_bad_usage() {
        assert_eq!(run(&["--help".into()]).unwrap(), ExitCode::SUCCESS);
        assert_eq!(run(&[]).unwrap(), ExitCode::SUCCESS);
        assert!(run(&["nope".into()]).is_err());
    }
}
