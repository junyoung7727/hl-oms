//! Rows written per hour as soon as the hour is complete (ADR-048) give
//! the same bytes as the build that held a topic's whole date: every L1
//! file, every commit record and the date's metrics lines match the golden
//! hashes, for every `--threads` and small channel set. The hashes were
//! made by the build before ADR-048; those of the L1 files were made again
//! for contract_ver 2 (`book_msg.venue_cts_ns`, `bybit-2`), by a build that
//! gave the hashes before ADR-048 with the version 1 tables and `bybit-1`.
//! Also: one replay holds at most about two hours of rows.

mod common;

use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use common::synth::{
    H_NS, MIN_NS, SEC_NS, Synth, book_frame, for_symbol, instruments_body_for, note, ticker_frame,
    trade_frame, ws,
};
use md_archiver::build::{Built, Settings, build_date};
use md_archiver::commit::{commit, l1_files};
use md_archiver::metrics::date_lines;
use md_archiver::parquet_out::WriteSettings;
use md_archiver::registry;
use md_lake::fs::RealFs;
use md_lake::qraw::Record;
use md_lake::time::date_start;
use serde_json::json;
use sha2::{Digest, Sha256};

const P: &str = "2026-02-01";
const D: &str = "2026-02-02";
/// The first session (from before P) and a later one, both of collector md1.
const S: i64 = 1_769_000_000_000_000_000;
const S2: i64 = 1_769_990_000_000_000_000;

fn t0() -> i64 {
    date_start(D).expect("date")
}

fn at(h: i64, m: i64, s: i64) -> i64 {
    t0() + h * H_NS + m * MIN_NS + s * SEC_NS
}

/// A book topic over the whole date with what can move a row out of its
/// hour's turn: the replay of P, a handover across 02:00, a `stale` note,
/// a resnapshot and a sequence gap, a later session's record of 05:59 in
/// the 06 segment, a late write of 08:59 in the 09 segment and records up
/// to the last instant of the date.
fn btc_book() -> (Vec<Record>, Vec<Record>, Vec<Record>, Vec<Record>) {
    let snap = |t: i64, c: u32, f: u64, u: i64, px: i64| {
        ws(
            t,
            c,
            f,
            book_frame("snapshot", t, u, &[(px, 1000)], &[(px + 1, 1000)]),
        )
    };
    let delta = |t: i64, c: u32, f: u64, u: i64, q: i64| {
        ws(t, c, f, book_frame("delta", t, u, &[(4200, q)], &[]))
    };
    let p0 = date_start(P).expect("date");
    let mut prev = vec![snap(p0 + 23 * H_NS + 30 * MIN_NS, 1, 1, 1, 4200)];
    for (k, m) in [40, 50].iter().enumerate() {
        prev.push(delta(
            p0 + 23 * H_NS + m * MIN_NS,
            1,
            2 + k as u64,
            2 + k as i64,
            900 + k as i64,
        ));
    }
    let mut d = Vec::new();
    // conn 1: every 5 minutes from 00:00 to 02:05 (one at 01:00:00 exactly).
    let (mut u1, mut f1) = (3, 3);
    for k in 0..=25 {
        u1 += 1;
        f1 += 1;
        d.push(delta(at(0, 5 * k, 0), 1, f1, u1, 100 + k));
    }
    // conn 2: snapshot at 01:58 while conn 1 lives (handover), then every
    // 5 minutes to 03:55; the note ends the book at 03:10; a snapshot at
    // 03:30 on the live run (resnapshot); u 61 missing (seq_gap at 04:15);
    // a snapshot at 04:40; deltas to 06:50.
    let (mut u2, mut f2) = (40, 1);
    d.push(snap(at(1, 58, 0), 2, f2, u2, 4200));
    for k in 0..24 {
        u2 += 1;
        f2 += 1;
        d.push(delta(at(2, 5 * k, 30), 2, f2, u2, 200 + k));
    }
    f2 += 1;
    u2 = 50;
    d.push(snap(at(3, 30, 10), 2, f2, u2, 4190));
    for k in 0..12 {
        u2 += 1;
        if u2 == 61 {
            u2 += 1;
        }
        f2 += 1;
        d.push(delta(at(4, 5 * k, 20), 2, f2, u2, 300 + k));
    }
    f2 += 1;
    u2 = 70;
    d.push(snap(at(4, 40, 0), 2, f2, u2, 4210));
    for k in 0..26 {
        u2 += 1;
        f2 += 1;
        d.push(delta(at(4, 45 + 5 * k, 0), 2, f2, u2, 400 + k));
    }
    // 09:00 to 09:30, then hours 10 to 23 at hh:15, then 23:59:59.999999999.
    for k in 0..4 {
        u2 += 1;
        f2 += 1;
        d.push(delta(at(9, 10 * k, 0), 2, f2, u2, 500 + k));
    }
    let mut tail = Vec::new();
    for h in 10..24 {
        u2 += 1;
        f2 += 1;
        tail.push(delta(at(h, 15, 0), 2, f2, u2, 600 + h));
    }
    u2 += 1;
    f2 += 1;
    tail.push(delta(t0() + 24 * H_NS - 1, 2, f2, u2, 700));
    d.extend(tail);
    d.sort_by_key(|r| (r.recv_ns, r.conn_id));
    // The later session's conn 7: a snapshot of 05:59:30 in the 06 segment.
    let s2 = vec![snap(at(5, 59, 30), 7, 1, 900, 4220)];
    // A late write on conn 2: 08:59:00 in the 09 segment, after 09:30.
    let late = vec![delta(at(8, 59, 0), 2, 9_000, 9_000, 999)];
    (prev, d, s2, late)
}

/// Every 20 minutes from 00:10 to 23:50 on conn 3, none from 12:00 to
/// 15:30: the 15:30 record brings the checkpoints of 12:00 to 15:00.
fn eth_book() -> Vec<Record> {
    let mut v = vec![ws(
        at(0, 10, 0),
        3,
        1,
        for_symbol(
            book_frame("snapshot", at(0, 10, 0), 1, &[(3000, 5)], &[(3001, 5)]),
            "ETHUSDT",
        ),
    )];
    let mut u = 1;
    for k in 1..72 {
        let t = at(0, 10 + 20 * k, 0);
        if (at(12, 0, 0)..at(15, 30, 0)).contains(&t) {
            continue;
        }
        u += 1;
        v.push(ws(
            t,
            3,
            u as u64,
            for_symbol(book_frame("delta", t, u, &[(3000, k)], &[]), "ETHUSDT"),
        ));
    }
    v
}

/// Trades: a repeat of P's `p1`, one id twice in a message, a handover in
/// hour 01 with repeats, an id kept from a later-read record of the later
/// session, and trades to 23:59.
fn btc_trades() -> (Vec<Record>, Vec<Record>, Vec<Record>) {
    let p0 = date_start(P).expect("date");
    let tr = |t: i64, c: u32, f: u64, ids: &[&str]| ws(t, c, f, trade_frame(t, ids));
    let prev = vec![tr(p0 + 23 * H_NS + 59 * MIN_NS, 1, 1, &["p1"])];
    let mut d = vec![
        tr(at(0, 0, 1), 1, 2, &["p1", "a1"]),
        tr(at(0, 0, 2), 1, 3, &["m1", "m1"]),
    ];
    let ids: Vec<String> = (0..13).map(|k| format!("c1-{k}")).collect();
    for (k, id) in ids.iter().enumerate() {
        d.push(tr(at(0, 10 * k as i64, 30), 1, 4 + k as u64, &[id]));
    }
    // conn 2 from 01:59; it repeats 02:00:30's c1-12 later and c1-11.
    d.push(tr(at(1, 59, 0), 2, 1, &["c1-11", "h1"]));
    d.push(tr(at(2, 0, 40), 2, 2, &["c1-12", "h2"]));
    d.push(tr(at(5, 59, 50), 2, 3, &["z"]));
    for h in 6..24 {
        let id = format!("e{h}");
        d.push(tr(at(h, 30, 0), 2, 4 + h as u64, &[&id]));
    }
    d.sort_by_key(|r| (r.recv_ns, r.conn_id));
    // The later session's conn 8 in the 06 segment: z at 05:59:40.
    let s2 = vec![tr(at(5, 59, 40), 8, 1, &["z", "s2"])];
    (prev, d, s2)
}

fn tickers(symbol: &str, conn: u32) -> Vec<Record> {
    (0..48)
        .map(|k| {
            let t = at(0, 30 * k, 7);
            let kind = if k == 0 { "snapshot" } else { "delta" };
            ws(
                t,
                conn,
                1 + k as u64,
                for_symbol(ticker_frame(kind, t, 42_000 + k), symbol),
            )
        })
        .collect()
}

fn scenario(dir: &Path) {
    let p0 = date_start(P).expect("date");
    let mut s = Synth::default();
    let body = instruments_body_for(&["BTCUSDT", "ETHUSDT"]);
    s.instruments_body(S, p0 + 23 * H_NS, body.clone());
    s.instruments_body(S, t0() + 100_000_000, body);
    let (prev, d, s2, late) = btc_book();
    s.topic("orderbook.50", S, prev);
    s.topic("orderbook.50", S, d);
    s.late("orderbook.50", "BTCUSDT", S2, at(6, 0, 0), s2);
    s.late("orderbook.50", "BTCUSDT", S, at(9, 0, 0), late);
    s.topic_for("orderbook.50", "ETHUSDT", S, eth_book());
    let (prev, d, s2) = btc_trades();
    s.topic("publicTrade", S, prev);
    s.topic("publicTrade", S, d);
    s.late("publicTrade", "BTCUSDT", S2, at(6, 0, 0), s2);
    s.topic_for("tickers", "BTCUSDT", S, tickers("BTCUSDT", 4));
    s.topic_for("tickers", "ETHUSDT", S, tickers("ETHUSDT", 5));
    let topics = json!([{"market": "linear", "channel": "orderbook.50", "symbol": "BTCUSDT"}]);
    s.session(
        D,
        "md1",
        S,
        vec![note(
            at(3, 10, 0),
            json!({"note": "stale", "writer": "md1", "conn_id": null, "topics": topics,
                   "start_recv_ns": at(3, 10, 0), "end_recv_ns": at(3, 20, 0), "detail": {}}),
        )],
    );
    s.write(dir);
}

/// The first 128 bits of the SHA-256, in hex (a full digest reads as a
/// secret to `tools/ci/secret_scan.sh`).
fn hex(b: &[u8]) -> String {
    hex::encode(&Sha256::digest(b)[..16])
}

/// The commit record of a date: what `commit` and the run log read.
fn record(b: &Built) -> String {
    let mut s = format!("{} files", b.date);
    for f in &b.files {
        let _ = write!(s, " {}:{}:{}", f.path, f.table.name(), f.rows);
    }
    let _ = write!(
        s,
        " gaps {:?} unattributed {} l0 {} {:?} dup {} crossed {} px {:?}",
        b.gap_rows_by_kind,
        b.unattributed_trade_drops,
        b.l0_bytes,
        b.l0_bytes_by_channel,
        b.trade_dup_rows,
        b.crossed_book_rows,
        b.trade_px,
    );
    s
}

/// `path sha256` of every L1 file of P and D, and per date the hashes of
/// the commit record and of the metrics lines; and the builds.
fn build(dir: &Path, small: &[&str], threads: usize, hold: bool) -> (Vec<String>, Vec<Built>) {
    let fs = RealFs::new(dir);
    let venue = registry::venue("bybit").expect("bybit");
    let settings = Settings {
        small_channels: small.iter().map(|c| c.to_string()).collect(),
        threads,
        hold_date: hold,
        write: WriteSettings {
            builder_ver: "1",
            ..WriteSettings::default()
        },
        ..Settings::default()
    };
    let mut lines = Vec::new();
    let mut builds = Vec::new();
    for d in [P, D] {
        let built = build_date(dir, fs.as_ref(), venue, d, &settings)
            .unwrap_or_else(|e| panic!("{d}: {e}"));
        commit(dir, "bybit", &built, None).expect("commit");
        for p in l1_files(dir, "bybit", d).expect("list") {
            lines.push(format!(
                "{p} {}",
                hex(&fs::read(dir.join(&p)).expect("read"))
            ));
        }
        lines.push(format!("record {d} {}", hex(record(&built).as_bytes())));
        let m = date_lines("bybit", &built).expect("lines");
        lines.push(format!("metrics {d} {}", hex(m.as_bytes())));
        builds.push(built);
    }
    (lines, builds)
}

const VARIANTS: [(&str, &[&str]); 3] = [
    ("default", &["publicTrade", "tickers"]),
    ("hourly", &[]),
    ("all-day", &["orderbook.50", "publicTrade", "tickers"]),
];

fn golden_path() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/stream_golden.txt")
}

/// The golden file holds `variant path sha256` lines
/// (`MD_ARCHIVER_WRITE_STREAM_GOLDEN=1` rewrites it).
#[test]
fn streamed_hours_give_the_bytes_of_the_whole_day_build() {
    let mut got = String::new();
    for (name, small) in VARIANTS {
        let mut first: Option<Vec<String>> = None;
        // The last run holds the whole date (`Settings::hold_date`).
        for (threads, hold) in [(1, false), (3, false), (1, true)] {
            let dir = common::test_dir(&format!("stream_{name}_{threads}_{hold}"));
            scenario(&dir);
            let (lines, _) = build(&dir, small, threads, hold);
            match &first {
                None => first = Some(lines),
                Some(f) => assert_eq!(f, &lines, "{name}: --threads {threads} hold {hold}"),
            }
        }
        for l in first.expect("built") {
            let _ = writeln!(got, "{name} {l}");
        }
    }
    if std::env::var("MD_ARCHIVER_WRITE_STREAM_GOLDEN").is_ok() {
        fs::create_dir_all(golden_path().parent().expect("dir")).expect("mkdir");
        fs::write(golden_path(), &got).expect("write golden");
    }
    let want = fs::read_to_string(golden_path()).expect("golden");
    let (g, w): (Vec<&str>, Vec<&str>) = (got.lines().collect(), want.lines().collect());
    for (a, b) in g.iter().zip(&w) {
        assert_eq!(a, b, "first line that differs");
    }
    assert_eq!(g.len(), w.len());
}

/// The scenario has what the test claims: the late rows, the handovers,
/// the note's end, the gap kinds and rows in many hours.
#[test]
fn the_scenario_has_its_cases() {
    let dir = common::test_dir("stream_cases");
    scenario(&dir);
    let (lines, builds) = build(&dir, &["publicTrade", "tickers"], 1, false);
    let d = &builds[1];
    for kind in ["handover", "resnapshot", "seq_gap", "stale"] {
        assert!(
            d.gap_rows_by_kind.get(kind).is_some_and(|n| *n > 0),
            "{kind}: {:?}",
            d.gap_rows_by_kind
        );
    }
    assert!(
        !d.gap_rows_by_kind.contains_key("parse_error"),
        "{:?}",
        d.gap_rows_by_kind
    );
    assert!(
        d.trade_dup_rows >= 4,
        "p1, m1, c1-11, c1-12, z: {}",
        d.trade_dup_rows
    );
    let hours = lines
        .iter()
        .filter(|l| l.contains("channel=orderbook.50/date=2026-02-02/hour="))
        .count();
    assert_eq!(hours, 24, "a book file for every hour");
    // The 05:59:30 snapshot sits after 06:xx rows in L0 yet lands in hour 05.
    let rows = common::read_rows(&dir.join(
        "crypto/l1/book_msg/venue=bybit/market=linear/channel=orderbook.50/date=2026-02-02/hour=05.parquet",
    ));
    assert!(
        rows.iter().any(|r| r["conn_id"] == 7),
        "the later session's row"
    );
    let rows = common::read_rows(&dir.join(
        "crypto/l1/book_msg/venue=bybit/market=linear/channel=orderbook.50/date=2026-02-02/hour=08.parquet",
    ));
    assert!(
        rows.iter().any(|r| r["update_id"] == 9_000),
        "the late write"
    );
    // ETHUSDT's checkpoints of 12:00 to 14:00 come with its 15:30 record.
    for h in 12..15 {
        let rows = common::read_rows(&dir.join(format!(
            "crypto/l1/book_msg/venue=bybit/market=linear/channel=orderbook.50/date=2026-02-02/hour={h}.parquet"
        )));
        assert!(
            rows.iter()
                .any(|r| r["symbol"] == "ETHUSDT" && r["kind"] == 2),
            "hour {h}"
        );
    }
}

/// One record a minute for the whole date on one topic of `channel`.
fn minute_day(dir: &Path, channel: &str) {
    let mut s = Synth::default();
    s.instruments_body(S, t0() - H_NS, instruments_body_for(&["BTCUSDT"]));
    let recs: Vec<Record> = (0..24 * 60)
        .map(|k| {
            let t = t0() + k * MIN_NS + SEC_NS;
            let f = 1 + k as u64;
            let payload = match channel {
                "orderbook.50" if k == 0 => {
                    book_frame("snapshot", t, 1, &[(4200, 1000)], &[(4201, 1000)])
                }
                "orderbook.50" => book_frame("delta", t, 1 + k, &[(4200, 1000 + k)], &[]),
                "publicTrade" => trade_frame(t, &[&format!("t{k}")]),
                _ => ticker_frame(if k == 0 { "snapshot" } else { "delta" }, t, 42_000 + k),
            };
            ws(t, 1, f, payload)
        })
        .collect();
    s.topic(channel, S, recs);
    s.write(dir);
}

/// ADR-048: a replay holds the rows of the hour it reads and of the hour
/// before at most, not those of the whole date (1 440 rows here), for an
/// hour file and for a day file alike.
#[test]
fn a_replay_holds_about_two_hours_of_rows() {
    for channel in ["orderbook.50", "publicTrade", "tickers"] {
        for small in [false, true] {
            let dir = common::test_dir(&format!("held_{channel}_{small}"));
            minute_day(&dir, channel);
            let fs = RealFs::new(&dir);
            let venue = registry::venue("bybit").expect("bybit");
            let settings = Settings {
                small_channels: if small {
                    [channel.to_string()].into()
                } else {
                    Default::default()
                },
                threads: 1,
                ..Settings::default()
            };
            let built = build_date(&dir, fs.as_ref(), venue, D, &settings).expect("build");
            let rows: u64 = built
                .files
                .iter()
                .filter(|f| f.path.contains(&format!("channel={channel}/")))
                .map(|f| f.rows)
                .sum();
            assert!(rows >= 24 * 60, "{channel}: {rows} rows");
            assert!(
                built.max_rows_held <= 2 * 60 + 2,
                "{channel} small={small}: {} rows held of {rows}",
                built.max_rows_held
            );
        }
    }
}

/// ADR-048: the id table keeps a lowercase UUID in 16 bytes; ids stay equal
/// exactly when their strings are (an uppercase twin is another trade).
#[test]
fn uuid_trade_ids_are_compared_as_strings() {
    let dir = common::test_dir("stream_uuid_ids");
    let mut s = Synth::default();
    s.instruments_body(S, t0() - H_NS, instruments_body_for(&["BTCUSDT"]));
    let a = "e6bdfb4f-db00-5d35-99ff-d72efd8e035f";
    let a_upper = "E6BDFB4F-DB00-5D35-99FF-D72EFD8E035F";
    let b = "8d364ea2-58f2-5459-a007-4f0d805e4331";
    let not_uuid = "e6bdfb4f-db00-5d35-99ff-d72efd8e035g";
    let tr = |t: i64, f: u64, ids: &[&str]| ws(t, 1, f, trade_frame(t, ids));
    s.topic(
        "publicTrade",
        S,
        vec![
            tr(at(0, 1, 0), 1, &[a, b]),
            tr(at(0, 2, 0), 2, &[a_upper, not_uuid]),
            // A repeat keeps the time of its trade.
            ws(at(3, 0, 0), 1, 3, trade_frame(at(0, 1, 0), &[b, a])),
        ],
    );
    s.write(&dir);
    let fs = RealFs::new(&dir);
    let venue = registry::venue("bybit").expect("bybit");
    let built = build_date(&dir, fs.as_ref(), venue, D, &Settings::default()).expect("build");
    commit(&dir, "bybit", &built, None).expect("commit");
    let rows = common::read_rows(&dir.join(
        "crypto/l1/trade/venue=bybit/market=linear/channel=publicTrade/date=2026-02-02/day.parquet",
    ));
    let ids: Vec<&str> = rows
        .iter()
        .map(|r| r["trade_id"].as_str().expect("id"))
        .collect();
    assert_eq!(ids, [a, b, a_upper, not_uuid]);
    assert_eq!(built.trade_dup_rows, 2, "b and a again at 03:00");
}
