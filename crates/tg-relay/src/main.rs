//! `tg-relay --listen 127.0.0.1:<port>`: Alertmanager's `api_url` for
//! Telegram (ADR-042). Exit code 2: a wrong command line or a listen address
//! that is not loopback (a restart does not help); 1: it cannot listen.

use std::net::SocketAddr;

use tg_relay::{Relay, RelayConfig};

const USAGE: &str = "usage: tg-relay --listen 127.0.0.1:<port>";

fn listen_address(args: &[String]) -> Result<SocketAddr, String> {
    let value = match args {
        [flag, v] if flag == "--listen" => v.as_str(),
        [one] => one
            .strip_prefix("--listen=")
            .ok_or_else(|| USAGE.to_string())?,
        _ => return Err(USAGE.into()),
    };
    let addr: SocketAddr = value
        .parse()
        .map_err(|_| format!("--listen {value:?} is not an address and port; {USAGE}"))?;
    if !addr.ip().is_loopback() {
        return Err(format!("--listen {addr} is not a loopback address"));
    }
    Ok(addr)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let addr = match listen_address(&args) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("tg-relay: {e}");
            std::process::exit(2);
        }
    };
    match Relay::start(addr, RelayConfig::telegram()) {
        Ok(r) => r.wait(),
        Err(e) => {
            eprintln!("tg-relay: {e}");
            std::process::exit(1);
        }
    }
}
