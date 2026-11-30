//! Periodic terminal status for commands that block on a child or a byte stream.

use std::io;
use std::process::{Child, ExitStatus};
use std::thread;
use std::time::{Duration, Instant};

const INTERVAL: Duration = Duration::from_secs(2);

/// Wait for a child, printing an elapsed line every two seconds so a long
/// command is never silent in the terminal. Returns within one interval of exit.
pub fn wait(child: &mut Child, label: &str) -> io::Result<ExitStatus> {
    let started = Instant::now();
    let mut last = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        if last.elapsed() >= INTERVAL {
            last = Instant::now();
            println!("  {label:<10}{}s", started.elapsed().as_secs());
        }
        thread::sleep(Duration::from_millis(200));
    }
}

/// The one byte-progress line the backup streams report with.
pub fn bytes(label: &str, sent: u64, total: u64, started: Instant) -> String {
    let elapsed = started.elapsed().as_secs_f64().max(1.0);
    let megabytes = sent as f64 / 1_048_576.0;
    let rate = megabytes / elapsed;
    if total > 0 {
        let percent = (sent * 100 / total).min(99);
        format!(
            "{label}: {percent}% ({megabytes:.1} / {:.1} MB, {rate:.1} MB/s)",
            total as f64 / 1_048_576.0
        )
    } else {
        format!("{label}: {megabytes:.1} MB ({rate:.1} MB/s)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;
    use std::time::Duration;

    #[test]
    fn bytes_reports_percent_rate_and_the_open_ended_form() {
        let now = Instant::now() - Duration::from_secs(2);
        assert_eq!(
            bytes("firefox upload", 1_048_576, 4_194_304, now),
            "firefox upload: 25% (1.0 / 4.0 MB, 0.5 MB/s)"
        );
        assert_eq!(
            bytes("firefox upload", 8_388_608, 4_194_304, now),
            "firefox upload: 99% (8.0 / 4.0 MB, 4.0 MB/s)"
        );
        assert_eq!(
            bytes("firefox upload", 1_048_576, 0, now),
            "firefox upload: 1.0 MB (0.5 MB/s)"
        );
    }

    #[test]
    fn wait_returns_the_status_of_a_finished_child() {
        #[cfg(windows)]
        let mut child = Command::new("cmd").args(["/c", "exit 7"]).spawn().unwrap();
        #[cfg(not(windows))]
        let mut child = Command::new("sh").args(["-c", "exit 7"]).spawn().unwrap();
        let status = wait(&mut child, "probe").unwrap();
        assert_eq!(status.code(), Some(7));
    }
}
