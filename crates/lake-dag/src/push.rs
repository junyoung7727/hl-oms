//! One blocking push to the loopback VictoriaMetrics, for the batch jobs
//! (`md-archiver`, `md-lake`). The retry bound uses the steady clock.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::{Duration, Instant};

/// VictoriaMetrics' path for the Prometheus text format.
pub const IMPORT_PATH: &str = "/api/v1/import/prometheus";

/// Retries of one push. Each attempt connects, writes and reads within
/// `per_try` and within what is left of `total`; non-2xx answers and I/O
/// errors are retried after `pause`, up to `attempts` in all.
#[derive(Debug, Clone, Copy)]
pub struct Retry {
    pub attempts: u32,
    pub pause: Duration,
    pub per_try: Duration,
    pub total: Duration,
}

impl Retry {
    /// Four attempts, 2 s apart, 5 s each, 30 s in all, as the daily-job
    /// handler (판단(모델 아님)).
    pub const DEFAULT: Retry = Retry {
        attempts: 4,
        pause: Duration::from_secs(2),
        per_try: Duration::from_secs(5),
        total: Duration::from_secs(30),
    };
}

/// Where the metrics go.
#[derive(Debug, Clone)]
pub struct Vm {
    pub addr: SocketAddr,
    pub retry: Retry,
}

impl Vm {
    /// `--vm <addr>`: a loopback address and port only.
    pub fn parse(v: &str) -> Result<Vm, String> {
        let addr: SocketAddr = v
            .parse()
            .map_err(|_| format!("--vm {v:?} is not an address and port (127.0.0.1:<port>)"))?;
        if !addr.ip().is_loopback() {
            return Err(format!("--vm {addr} is not a loopback address"));
        }
        Ok(Vm {
            addr,
            retry: Retry::DEFAULT,
        })
    }
}

/// One POST; the HTTP status of the answer.
fn post_once(addr: SocketAddr, body: &str, limit: Duration) -> Result<u16, String> {
    let end = Instant::now() + limit;
    let left = || {
        end.checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or_else(|| "timed out".to_string())
    };
    let mut s = TcpStream::connect_timeout(&addr, left()?).map_err(|e| format!("connect: {e}"))?;
    let request = format!(
        "POST {IMPORT_PATH} HTTP/1.1\r\nHost: {addr}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    s.set_write_timeout(Some(left()?))
        .and_then(|()| s.write_all(request.as_bytes()))
        .map_err(|e| format!("write: {e}"))?;
    // The status line only, within 1 KiB.
    let mut got = Vec::new();
    let mut buf = [0u8; 256];
    let line_end = loop {
        if let Some(i) = got.windows(2).position(|w| w == b"\r\n") {
            break i;
        }
        if got.len() > 1024 {
            return Err("no status line in the first 1 KiB".into());
        }
        s.set_read_timeout(Some(left()?))
            .map_err(|e| format!("read: {e}"))?;
        let n = s.read(&mut buf).map_err(|e| format!("read: {e}"))?;
        if n == 0 {
            return Err("closed before an answer".into());
        }
        got.extend_from_slice(&buf[..n]);
    };
    let line = String::from_utf8_lossy(&got[..line_end]);
    let mut words = line.split_whitespace();
    match (
        words.next(),
        words.next().and_then(|c| c.parse::<u16>().ok()),
    ) {
        (Some(v), Some(code)) if v.starts_with("HTTP/1.") => Ok(code),
        _ => Err("not an HTTP status line".into()),
    }
}

/// Posts `body` until VictoriaMetrics answers 2xx, within `vm.retry`.
pub fn push(vm: &Vm, body: &str) -> Result<(), String> {
    let retry = &vm.retry;
    let start = Instant::now();
    let left = || retry.total.saturating_sub(start.elapsed());
    let mut last = "no attempt within the total time".to_string();
    for attempt in 1..=retry.attempts {
        // After `total` each attempt times out at once.
        match post_once(vm.addr, body, retry.per_try.min(left())) {
            Ok(code) if (200..300).contains(&code) => return Ok(()),
            Ok(code) => last = format!("attempt {attempt}: HTTP {code}"),
            Err(e) => last = format!("attempt {attempt}: {e}"),
        }
        if attempt < retry.attempts {
            std::thread::sleep(retry.pause.min(left()));
        }
    }
    Err(format!(
        "VictoriaMetrics at {} did not take the metrics: {last}",
        vm.addr
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_loopback_address_is_taken() {
        assert!(Vm::parse("127.0.0.1:8428").is_ok());
        assert!(Vm::parse("[::1]:8428").is_ok());
        for bad in [
            "10.0.0.1:8428",
            "0.0.0.0:8428",
            "localhost:8428",
            "127.0.0.1",
            "",
        ] {
            assert!(Vm::parse(bad).is_err(), "{bad}");
        }
    }
}
