//! The usual frame read without a `serde_json::Value`: the text fields stay
//! in the frame's bytes. `None` means only "not here": `parse` and
//! `route` then read the frame the general way, which also names the error.
//! The general way alone builds the whole JSON of a message twice: it was
//! about 40 % of the archiver's time (324 s for 2026-12-05, 138 s with this
//! and with fewer trade ids, 2026-12-25).

use md_core::adapter::Instrument;
use md_core::{BookUpdate, Level, Normalized, Side, StreamKey, Trade};
use serde::Deserialize;

const MS: i64 = 1_000_000;

fn read<'a, T: Deserialize<'a>>(frame: &'a [u8]) -> Option<T> {
    // serde does not check the UTF-8 of a field it skips; the general way does.
    serde_json::from_str(std::str::from_utf8(frame).ok()?).ok()
}

#[derive(Deserialize)]
struct Topic<'a> {
    topic: &'a str,
}

pub(crate) fn topic(frame: &[u8]) -> Option<&str> {
    read::<Topic>(frame).map(|t| t.topic)
}

fn is_topic(topic: &str, key: &StreamKey) -> bool {
    topic
        .strip_prefix(key.channel.as_str())
        .and_then(|rest| rest.strip_prefix('.'))
        == Some(key.symbol.as_str())
}

/// `md_core::decimal::to_int` for an unsigned decimal, without a copy.
fn decimal(s: &str, exp: i8) -> Option<i64> {
    let places = usize::try_from(-i32::from(exp)).ok()?;
    let (int, frac) = s.split_once('.').unwrap_or((s, "0"));
    if int.is_empty() || frac.is_empty() {
        return None;
    }
    let frac = frac.trim_end_matches('0');
    let zeros = places.checked_sub(frac.len())?;
    let mut n = 0i64;
    for c in int.bytes().chain(frac.bytes()) {
        if !c.is_ascii_digit() {
            return None;
        }
        n = n.checked_mul(10)?.checked_add(i64::from(c - b'0'))?;
    }
    for _ in 0..zeros {
        n = n.checked_mul(10)?;
    }
    Some(n)
}

fn positive(s: &str, exp: i8) -> Option<i64> {
    decimal(s, exp).filter(|n| *n > 0)
}

#[derive(Deserialize)]
struct Book<'a> {
    topic: &'a str,
    #[serde(rename = "type")]
    kind: &'a str,
    ts: i64,
    cts: Option<i64>,
    #[serde(borrow)]
    data: BookData<'a>,
}

#[derive(Deserialize)]
struct BookData<'a> {
    s: &'a str,
    #[serde(borrow)]
    b: Vec<(&'a str, &'a str)>,
    #[serde(borrow)]
    a: Vec<(&'a str, &'a str)>,
    u: i64,
    seq: Option<i64>,
}

pub(crate) fn book(
    key: &StreamKey,
    inst: &Instrument,
    frame: &[u8],
    recv_ns: i64,
) -> Option<Normalized> {
    let f: Book = read(frame)?;
    if !is_topic(f.topic, key) || f.data.s != key.symbol {
        return None;
    }
    let levels = |rows: &[(&str, &str)]| -> Option<Vec<Level>> {
        rows.iter()
            .map(|(px, qty)| {
                Some(Level {
                    px: positive(px, inst.px_exp)?,
                    qty: decimal(qty, inst.qty_exp)?,
                })
            })
            .collect()
    };
    let update = BookUpdate {
        key: key.clone(),
        venue_ts_ns: f.ts.checked_mul(MS)?,
        // A missing `cts` and a null one look the same here, and only the
        // first is allowed: the general way tells them apart.
        venue_cts_ns: Some(f.cts.filter(|ms| *ms >= 0)?.checked_mul(MS)?),
        recv_ns,
        update_id: Some(f.data.u),
        prev_update_id: None,
        first_update_id: None,
        venue_seq: f.data.seq,
        bids: levels(&f.data.b)?,
        asks: levels(&f.data.a)?,
        px_exp: inst.px_exp,
        qty_exp: inst.qty_exp,
    };
    match f.kind {
        "snapshot" => Some(Normalized::BookSnapshot(update)),
        "delta" => Some(Normalized::BookDelta(update)),
        _ => None,
    }
}

#[derive(Deserialize)]
struct Trades<'a> {
    topic: &'a str,
    #[serde(borrow)]
    data: Vec<OneTrade<'a>>,
}

#[derive(Deserialize)]
struct OneTrade<'a> {
    #[serde(rename = "T")]
    ts: i64,
    #[serde(rename = "s")]
    symbol: &'a str,
    #[serde(rename = "S")]
    side: &'a str,
    #[serde(rename = "v")]
    qty: &'a str,
    #[serde(rename = "p")]
    px: &'a str,
    #[serde(rename = "i")]
    id: &'a str,
    #[serde(rename = "BT", default)]
    block: bool,
    #[serde(rename = "RPI", default)]
    rpi: bool,
    seq: Option<i64>,
}

pub(crate) fn trades(
    key: &StreamKey,
    inst: &Instrument,
    frame: &[u8],
    recv_ns: i64,
) -> Option<Vec<Normalized>> {
    let f: Trades = read(frame)?;
    if !is_topic(f.topic, key) {
        return None;
    }
    f.data
        .iter()
        .map(|t| {
            if t.symbol != key.symbol {
                return None;
            }
            Some(Normalized::Trade(Trade {
                key: key.clone(),
                venue_ts_ns: t.ts.checked_mul(MS)?,
                recv_ns,
                trade_id: t.id.to_string(),
                side: match t.side {
                    "Buy" => Side::Buy,
                    "Sell" => Side::Sell,
                    _ => return None,
                },
                px: positive(t.px, inst.px_exp)?,
                qty: positive(t.qty, inst.qty_exp)?,
                px_exp: inst.px_exp,
                qty_exp: inst.qty_exp,
                venue_seq: t.seq,
                flags: u32::from(t.block) | (u32::from(t.rpi) << 1),
            }))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use md_core::decimal::to_int;

    #[test]
    fn a_decimal_is_the_one_of_md_core_or_none() {
        let texts = [
            "0",
            "0.0",
            "5",
            "5.",
            ".5",
            "",
            ".",
            "1.2.3",
            "-1",
            "+1",
            "1e3",
            " 1",
            "0.10",
            "0.123",
            "0.1230",
            "0.1234",
            "00012.5",
            "9223372036854775.807",
            "9223372036854775.808",
            "9223372036854775807",
            "99999999999999999999999",
            "0.000000",
            "１",
        ];
        for s in texts {
            for exp in [-3, 0, 2] {
                let general = to_int(s, exp).ok().filter(|_| !s.starts_with('-'));
                match decimal(s, exp) {
                    Some(n) => assert_eq!(Some(n), general, "{s:?} {exp}"),
                    // Only a value the general way takes too may be left to it.
                    None => assert!(general.is_none(), "{s:?} {exp}: {general:?}"),
                }
            }
        }
    }
}
