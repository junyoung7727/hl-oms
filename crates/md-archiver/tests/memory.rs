//! Peak memory of a large book day (spec R6, ADR-048), measured once by
//! hand in release mode and recorded in the PR; not part of the gate. The
//! same lake is built twice: as the archiver runs, writing each hour once
//! it is complete, and holding the whole date
//! (`MD_ARCHIVER_TEST_HOLD_DATE=1`, the build before ADR-048). The first
//! must stay within the budget and within 1/`MD_ARCHIVER_RSS_RATIO` of the
//! second (default 6, judgement, not a model):
//!
//! ```text
//! MD_ARCHIVER_RSS_ROWS=3200000 MD_ARCHIVER_RSS_BUDGET_MB=4096 cargo test --release -p md-archiver --test memory -- --ignored --nocapture
//! ```

mod common;

use std::process::Command;

use common::synth::{SEC_NS, Synth, book_frame, ws};
use md_lake::time::date_start;

#[test]
#[ignore = "large; run by hand"]
fn large_book_day_peak_rss() {
    let rows: i64 = std::env::var("MD_ARCHIVER_RSS_ROWS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(3_200_000);
    let dir = common::test_dir("large_book_day");
    let t0 = date_start("2026-02-02").expect("date");
    let s0 = t0 - 10 * SEC_NS;
    let mut s = Synth::default();
    s.instruments(s0, t0 + 1);
    let bids: Vec<(i64, i64)> = (0..50).map(|i| (42_000 - i, 100 + i)).collect();
    let asks: Vec<(i64, i64)> = (0..50).map(|i| (42_001 + i, 100 + i)).collect();
    let mut recs = vec![ws(
        t0 + SEC_NS,
        1,
        1,
        book_frame("snapshot", t0 + SEC_NS, 1, &bids, &asks),
    )];
    let step = (86_000 * SEC_NS) / rows;
    let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
    for k in 1..rows {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        let t = t0 + 2 * SEC_NS + k * step;
        let lv: Vec<(i64, i64)> = (0..4)
            .map(|j| {
                (
                    41_960 + ((x >> (j * 8)) % 80) as i64,
                    ((x >> 40) % 5_000) as i64,
                )
            })
            .collect();
        let (b, a) = lv.split_at(2);
        recs.push(ws(t, 1, 1 + k as u64, book_frame("delta", t, 1 + k, b, a)));
    }
    s.topic("orderbook.50", s0, recs);
    s.write(&dir);
    let peak = |hold: bool| -> u64 {
        let mut c = Command::new(env!("CARGO_BIN_EXE_md-archiver"));
        c.args([
            "run",
            "--venue",
            "bybit",
            "--threads",
            "1",
            "--disk-floor-bytes",
            "1",
            "--rebuild",
            "2026-02-02..2026-02-02",
            "--lake",
        ])
        .arg(&dir);
        if hold {
            c.env("MD_ARCHIVER_TEST_HOLD_DATE", "1");
        } else {
            c.env_remove("MD_ARCHIVER_TEST_HOLD_DATE");
        }
        let out = c.output().expect("run");
        let log = String::from_utf8_lossy(&out.stderr);
        eprintln!("{log}");
        assert!(out.status.success());
        log.lines()
            .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
            .find_map(|v| v["peak_rss_kb"].as_u64())
            .expect("peak_rss_kb")
    };
    let held = peak(true);
    let streamed = peak(false);
    eprintln!(
        "rows {rows}: peak RSS {} MB writing each hour when complete, {} MB holding the whole date",
        streamed / 1024,
        held / 1024
    );
    let budget_mb: u64 = std::env::var("MD_ARCHIVER_RSS_BUDGET_MB")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(4096);
    assert!(
        streamed / 1024 <= budget_mb,
        "peak {} MB over the budget {budget_mb} MB",
        streamed / 1024
    );
    let ratio: u64 = std::env::var("MD_ARCHIVER_RSS_RATIO")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(6);
    assert!(
        streamed * ratio <= held,
        "peak {} MB is more than 1/{ratio} of the whole date's {} MB",
        streamed / 1024,
        held / 1024
    );
}
