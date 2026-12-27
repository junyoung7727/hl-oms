//! The logic of the `omsctl` command-line tool: arguments to one request on
//! a local socket, and the answer as text. It is a library module so that a
//! process-level test can run the tool's own code against a node; the
//! binary only collects the arguments, prints and sets the exit status.

use crate::client::{Client, ClientError, now_us};
use crate::*;
use std::path::PathBuf;

fn opt(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1))
        .cloned()
}

fn need(args: &[String], name: &str) -> Result<String, String> {
    opt(args, name).ok_or_else(|| format!("missing {name}"))
}

fn parse<T, E: std::fmt::Display>(what: &str, r: Result<T, E>) -> Result<T, String> {
    r.map_err(|e| format!("{what}: {e}"))
}

fn target_strategy(args: &[String]) -> Result<Option<StrategyId>, String> {
    opt(args, "--target-strategy")
        .map(|s| parse("--target-strategy", StrategyId::new(s)))
        .transpose()
}

fn order_ref(args: &[String]) -> Result<(Option<OrderId>, Option<ClientOrderId>), String> {
    let order = opt(args, "--order")
        .map(|s| parse("--order", s.parse::<u64>()).map(OrderId))
        .transpose()?;
    let key = opt(args, "--key")
        .map(|s| parse("--key", ClientOrderId::new(s)))
        .transpose()?;
    if order.is_none() && key.is_none() {
        return Err("name an order with --order or --key".into());
    }
    Ok((order, key))
}

fn build(cmd: &str, args: &[String]) -> Result<Op, String> {
    Ok(match cmd {
        "status" => Op::Status,
        "open" => Op::ListOpen,
        "snapshot" => Op::Snapshot,
        "new" => {
            let side = match need(args, "--side")?.as_str() {
                "buy" => Side::Buy,
                "sell" => Side::Sell,
                other => return Err(format!("--side: {other}")),
            };
            let tif = match opt(args, "--tif").as_deref().unwrap_or("gtc") {
                "gtc" => Tif::Gtc,
                "ioc" => Tif::Ioc,
                "alo" => Tif::Alo,
                other => return Err(format!("--tif: {other}")),
            };
            let ttl_ms: u64 = parse(
                "--ttl-ms",
                opt(args, "--ttl-ms")
                    .unwrap_or_else(|| "5000".into())
                    .parse(),
            )?;
            Op::NewOrder {
                client_order_id: parse("--key", ClientOrderId::new(need(args, "--key")?))?,
                instrument: parse(
                    "--instrument",
                    InstrumentId::new(need(args, "--instrument")?),
                )?,
                side,
                qty: parse("--qty", Qty::parse(&need(args, "--qty")?))?,
                px: parse("--px", Px::parse(&need(args, "--px")?))?,
                tif,
                reduce_only: args.iter().any(|a| a == "--reduce-only"),
                expires_at: now_us() + ttl_ms * 1000,
                market_ref: None,
            }
        }
        "cancel" => {
            let (order_id, client_order_id) = order_ref(args)?;
            Op::Cancel {
                order_id,
                client_order_id,
            }
        }
        "get" => {
            let (order_id, client_order_id) = order_ref(args)?;
            Op::GetOrder {
                order_id,
                client_order_id,
            }
        }
        "halt" => Op::Halt {
            strategy: target_strategy(args)?,
            note: need(args, "--note")?,
        },
        "resume" => Op::Resume {
            strategy: target_strategy(args)?,
            note: need(args, "--note")?,
        },
        "cancel-all" => Op::CancelAll {
            strategy: target_strategy(args)?,
            note: need(args, "--note")?,
        },
        "ack" => Op::AckMismatch {
            mismatch_id: parse("--id", need(args, "--id")?.parse())?,
            note: need(args, "--note")?,
        },
        "resolve" => Op::ResolveOrder {
            order_id: OrderId(parse("--order", need(args, "--order")?.parse())?),
            note: need(args, "--note")?,
        },
        "adjust" => Op::AdjustPosition {
            instrument: parse(
                "--instrument",
                InstrumentId::new(need(args, "--instrument")?),
            )?,
            strategy: target_strategy(args)?,
            delta: parse("--delta", SQty::parse(&need(args, "--delta")?))?,
            note: need(args, "--note")?,
        },
        "clear-reduce" => Op::ClearReduce {
            note: need(args, "--note")?,
        },
        "rebase-day" => Op::RebaseDay {
            note: need(args, "--note")?,
        },
        "set-peak" => Op::SetPeak {
            value: parse("--value", Amount::parse(&need(args, "--value")?))?,
            note: need(args, "--note")?,
        },
        "clear-hold" => Op::ClearHold {
            reason: match need(args, "--reason")?.as_str() {
                "kill" => HoldKind::Kill,
                "watcher_mismatch" => HoldKind::WatcherMismatch,
                "venue_change" => HoldKind::VenueChange,
                other => return Err(format!("--reason: {other} (kill, watcher_mismatch or venue_change)")),
            },
            note: need(args, "--note")?,
        },
        other => return Err(format!("unknown command {other}")),
    })
}

/// Runs one `omsctl` invocation: `args` are the command-line arguments
/// without the program name. Returns the text to print (the JSON answer).
/// `watch` writes each event to `events` as it arrives, one JSON object
/// per line, and returns only on an error (also when `events` cannot be
/// written to). No other command writes to `events`.
pub fn run(args: &[String], events: &mut dyn std::io::Write) -> Result<String, String> {
    let socket = PathBuf::from(need(args, "--socket")?);
    let strategy = opt(args, "--strategy");
    let flags_with_value = [
        "--socket",
        "--strategy",
        "--key",
        "--instrument",
        "--side",
        "--qty",
        "--px",
        "--tif",
        "--ttl-ms",
        "--order",
        "--note",
        "--id",
        "--delta",
        "--target-strategy",
        "--reason",
        "--value",
    ];
    let mut cmd = None;
    let mut i = 0;
    while i < args.len() {
        if flags_with_value.contains(&args[i].as_str()) {
            i += 2;
        } else if args[i].starts_with("--") {
            i += 1;
        } else {
            cmd = Some(args[i].clone());
            break;
        }
    }
    let cmd = cmd.ok_or("no command given")?;
    let mut client = Client::connect(&socket, strategy.as_deref()).map_err(|e| e.to_string())?;
    if cmd == "watch" {
        client.call(Op::Subscribe).map_err(|e| e.to_string())?;
        client
            .set_timeout(std::time::Duration::from_secs(3600))
            .map_err(|e| e.to_string())?;
        loop {
            let ev = client.next_event().map_err(|e| e.to_string())?;
            let line = serde_json::to_string(&ev).unwrap_or_default();
            writeln!(events, "{line}").map_err(|e| e.to_string())?;
        }
    }
    let op = build(&cmd, args)?;
    match client.call(op) {
        Ok(v) => Ok(serde_json::to_string_pretty(&v).unwrap_or_default()),
        Err(ClientError::Api(e)) => Err(format!("{:?}: {}", e.code, e.message)),
        Err(e) => Err(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(line: &str) -> Vec<String> {
        line.split(' ').map(String::from).collect()
    }

    /// U18b1. `clear-hold` takes one of the three holds and a note.
    #[test]
    fn clear_hold_parses_its_reason_and_note() {
        for (reason, kind) in [
            ("kill", HoldKind::Kill),
            ("watcher_mismatch", HoldKind::WatcherMismatch),
            ("venue_change", HoldKind::VenueChange),
        ] {
            let a = args(&format!("--reason {reason} --note checked"));
            assert_eq!(
                build("clear-hold", &a),
                Ok(Op::ClearHold {
                    reason: kind,
                    note: "checked".into()
                })
            );
        }
        assert!(build("clear-hold", &args("--reason reducing --note n")).unwrap_err().contains("--reason"));
        assert_eq!(build("clear-hold", &args("--note n")), Err("missing --reason".into()));
        assert_eq!(build("clear-hold", &args("--reason kill")), Err("missing --note".into()));
    }
}
