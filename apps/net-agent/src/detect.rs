//! NBMS seat detection: one thread per address of the /24, TCP connect to the
//! three client ports, a seat is any host that accepts at least one.

use crate::json::quote;
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

/// BarMonitor 9926/5800, BarRemoteSrv 16800.
pub const PORTS: [u16; 3] = [9926, 5800, 16800];

pub struct Host {
    pub ip: String,
    pub ports: Vec<u16>,
}

/// A seat is a host with at least one open NBMS port.
pub fn classify(open: &[u16]) -> bool {
    !open.is_empty()
}

pub fn scan(prefix: &str, timeout_ms: u64) -> Result<(usize, Vec<Host>), String> {
    let octets: Vec<u8> = prefix
        .split('.')
        .map(|p| p.parse::<u8>())
        .collect::<Result<_, _>>()
        .map_err(|_| format!("invalid --cidr {prefix:?}: expected three octets such as 192.168.1"))?;
    if octets.len() != 3 {
        return Err(format!(
            "invalid --cidr {prefix:?}: expected three octets such as 192.168.1"
        ));
    }
    let [a, b, c] = [octets[0], octets[1], octets[2]];
    let timeout = Duration::from_millis(timeout_ms);

    // 254 threads, each sequential over the ports: worst case is one timeout
    // chain per host instead of 762 queued probes.
    let handles: Vec<_> = (1..=254u8)
        .map(|last| {
            std::thread::spawn(move || {
                let addr = SocketAddr::from(([a, b, c, last], 0));
                let open: Vec<u16> = PORTS
                    .iter()
                    .copied()
                    .filter(|port| {
                        let target = SocketAddr::new(addr.ip(), *port);
                        TcpStream::connect_timeout(&target, timeout).is_ok()
                    })
                    .collect();
                classify(&open).then(|| Host {
                    ip: addr.ip().to_string(),
                    ports: open,
                })
            })
        })
        .collect();

    let hosts: Vec<Host> = handles
        .into_iter()
        .filter_map(|h| h.join().ok().flatten())
        .collect();
    Ok((254, hosts))
}

pub fn to_json(scanned: usize, hosts: &[Host]) -> String {
    let hosts: Vec<String> = hosts
        .iter()
        .map(|h| {
            let ports: Vec<String> = h.ports.iter().map(u16::to_string).collect();
            format!(
                "{{\"ip\":{},\"ports\":[{}],\"seat\":true}}",
                quote(&h.ip),
                ports.join(",")
            )
        })
        .collect();
    format!(
        "{{\"scanned\":{},\"seats\":{},\"hosts\":[{}]}}",
        scanned,
        hosts.len(),
        hosts.join(",")
    )
}

pub fn summary(prefix: &str, scanned: usize, seats: usize, elapsed: Duration) -> String {
    format!(
        "detect {prefix}.0/24: {scanned} scanned, {seats} seats in {:.1}s",
        elapsed.as_secs_f64()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seat_from_port_set() {
        assert!(classify(&[16800]));
        assert!(classify(&[9926, 5800]));
        assert!(!classify(&[]));
    }

    #[test]
    fn rejects_bad_cidr() {
        assert!(scan("192.168.1.5", 10).is_err());
        assert!(scan("192.168", 10).is_err());
        assert!(scan("not-an-ip", 10).is_err());
    }
}
