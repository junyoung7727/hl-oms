//! `unsealed_hours` (`lake_seal_lag_hours`) and the seal's first hour (F7,
//! ADR-041): an hour before the first hour is never sealed and is no lag.

mod common;

use std::sync::Arc;

use common::kit::{self, FixedClock, S, T14, classify, md};
use md_lake::fs::{Fs, RealFs};
use md_lake::seal::{SealSettings, Sealer, first_logged_hour, unsealed_hours};
use md_lake::time::HOUR_NS;

const OB: &str = "orderbook.50.BTCUSDT";

/// The seal of a sealer whose first hour is 14:00 of 2026-01-02, at `now`.
fn seal(fs: &Arc<dyn Fs>, now: i64) {
    let settings = SealSettings::new("bybit", "md_sealer", "0.1.0", "test", T14);
    let clock = FixedClock::at(now);
    Sealer::new(fs.clone(), settings)
        .seal(clock.as_ref(), &classify)
        .expect("seal");
}

/// A collector started at 13:22, before the first hour, with records in
/// hours 13, 14 and 15.
fn collector_from_1322(fs: &Arc<dyn Fs>) {
    let start = T14 - 38 * 60 * S;
    kit::write_open(
        fs,
        "md0",
        start,
        1,
        &[
            md(start + S, 1, 0, OB),
            md(T14 + S, 1, 1, OB),
            md(T14 + HOUR_NS + S, 1, 2, OB),
        ],
        false,
    );
}

#[test]
fn an_hour_before_the_first_hour_is_no_lag() {
    let dir = common::test_dir("lag-before-first-hour");
    let fs = RealFs::new(&dir);
    collector_from_1322(&fs);
    // 16:10: hours 14 and 15 are sealed; hour 13 is never sealed (F7).
    let now = T14 + 2 * HOUR_NS + 10 * 60 * S;
    seal(&fs, now);
    assert_eq!(kit::open_files(fs.as_ref(), "2026-01-02", 13).len(), 1);
    let got = unsealed_hours(fs.as_ref(), "bybit", now, 168).expect("list");
    assert_eq!(got, Vec::<i64>::new(), "no unsealed hour: lag 0");
}

#[test]
fn an_unsealed_hour_from_the_first_hour_on_still_counts() {
    let dir = common::test_dir("lag-from-first-hour");
    let fs = RealFs::new(&dir);
    collector_from_1322(&fs);
    seal(&fs, T14 + 2 * HOUR_NS + 10 * 60 * S);
    // The seal is behind: hours 16 and 17 still have their open files at 18:30.
    let s1 = T14 + 2 * HOUR_NS;
    kit::write_open(
        &fs,
        "md1",
        s1,
        1,
        &[md(s1 + S, 1, 0, OB), md(s1 + HOUR_NS + S, 1, 1, OB)],
        false,
    );
    let now = T14 + 4 * HOUR_NS + 30 * 60 * S;
    let got = unsealed_hours(fs.as_ref(), "bybit", now, 168).expect("list");
    assert_eq!(got, vec![T14 + 2 * HOUR_NS, T14 + 3 * HOUR_NS]);
    // A file left in the first hour itself counts.
    let first = dir.join("crypto/l0/_open/venue=bybit/date=2026-01-02/hour=14");
    std::fs::write(first.join("md0-1-c1.qraw.zst.partial"), b"").expect("write");
    let got = unsealed_hours(fs.as_ref(), "bybit", now, 168).expect("list");
    assert_eq!(got, vec![T14, T14 + 2 * HOUR_NS, T14 + 3 * HOUR_NS]);
}

#[test]
fn before_the_seals_first_run_every_open_hour_counts() {
    // A fresh install: no seal log yet, so no first hour is known and every
    // closed hour with an open file counts (a seal that never runs is lag).
    let dir = common::test_dir("lag-no-seal-log");
    let fs = RealFs::new(&dir);
    collector_from_1322(&fs);
    let now = T14 + 2 * HOUR_NS + 10 * 60 * S;
    let got = unsealed_hours(fs.as_ref(), "bybit", now, 168).expect("list");
    assert_eq!(got, vec![T14 - HOUR_NS, T14, T14 + HOUR_NS]);
}

#[test]
fn the_first_logged_hour_is_the_earliest_seal_log() {
    let dir = common::test_dir("first-logged-hour");
    let fs = RealFs::new(&dir);
    assert_eq!(first_logged_hour(fs.as_ref(), "bybit").expect("read"), None);
    let root = dir.join("crypto/l0/_seal/venue=bybit");
    for (date, name) in [
        // Not seal logs: an hour out of range, a temporary name.
        ("2026-01-01", "hour=24.json"),
        ("2026-01-01", "hour=05.json.tmp"),
        ("2026-01-02", "hour=15.json"),
        ("2026-01-02", "hour=14.json"),
        ("2026-01-03", "hour=00.json"),
    ] {
        let d = root.join(format!("date={date}"));
        std::fs::create_dir_all(&d).expect("mkdir");
        std::fs::write(d.join(name), b"").expect("write");
    }
    std::fs::write(root.join("not-a-date"), b"").expect("write");
    assert_eq!(
        first_logged_hour(fs.as_ref(), "bybit").expect("read"),
        Some(T14)
    );
    assert_eq!(first_logged_hour(fs.as_ref(), "okx").expect("read"), None);
}
