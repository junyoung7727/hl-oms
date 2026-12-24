//! Builds the lake files of strategy-engine's live-against-backtest test
//! (`crates/se-runtime/tests/data/stream` there) with the real archiver.
//! Ignored: run it when `frames.jsonl` changes.

mod common;

use std::collections::BTreeMap;
use std::path::PathBuf;

use common::synth::{SEC_NS, Synth, instruments_body_for, ws};
use md_archiver::build::{Settings, build_date};
use md_archiver::commit::{commit, l1_files};
use md_archiver::registry;
use md_lake::fs::RealFs;
use md_lake::qraw::Record;
use md_lake::time::date;
use serde_json::Value;

/// `STREAM_FIXTURE=<.../tests/data/stream> cargo test -p md-archiver --test stream_fixture -- --ignored`
#[test]
#[ignore = "writes a fixture of strategy-engine; needs STREAM_FIXTURE"]
fn stream_fixture() {
    let to = PathBuf::from(std::env::var("STREAM_FIXTURE").expect("STREAM_FIXTURE"));
    let text = std::fs::read_to_string(to.join("frames.jsonl")).expect("frames.jsonl");
    let mut topics: BTreeMap<String, Vec<Record>> = BTreeMap::new();
    let mut frame_no: BTreeMap<u32, u64> = BTreeMap::new();
    let mut first = None;
    for line in text.lines() {
        let v: Value = serde_json::from_str(line).expect("json");
        // What happened to a connection is not in raw_data.
        let Some(frame) = v["text"].as_str() else {
            continue;
        };
        let t = v["t"].as_i64().expect("t");
        let conn = u32::try_from(v["conn"].as_u64().expect("conn")).expect("conn");
        let no = frame_no.entry(conn).or_default();
        let topic: Value = serde_json::from_str(frame).expect("frame");
        let topic = topic["topic"].as_str().expect("topic");
        let symbol = topic.strip_prefix("publicTrade.").expect("a trade frame");
        let record = ws(t, conn, *no, frame.as_bytes().to_vec());
        topics.entry(symbol.to_string()).or_default().push(record);
        *no += 1;
        first.get_or_insert(t);
    }
    let start = first.expect("a frame") - 60 * SEC_NS;
    let mut s = Synth::default();
    let symbols: Vec<&str> = topics.keys().map(String::as_str).collect();
    s.instruments_body(start, start, instruments_body_for(&symbols));
    for (symbol, records) in &topics {
        s.topic_for("publicTrade", symbol, start, records.clone());
    }
    let dir = common::test_dir("stream_fixture");
    s.write(&dir);
    let day = date(start);
    let fs = RealFs::new(&dir);
    let venue = registry::venue("bybit").expect("bybit");
    let built = build_date(&dir, fs.as_ref(), venue, &day, &Settings::default()).expect("build");
    commit(&dir, "bybit", &built, None).expect("commit");
    for path in l1_files(&dir, "bybit", &day).expect("list") {
        let table = path.split('/').nth(2).expect("table");
        if matches!(table, "trade" | "gap") {
            let out = to.join("lake").join(&path);
            std::fs::create_dir_all(out.parent().expect("dir")).expect("create");
            std::fs::copy(dir.join(&path), &out).expect("copy");
            println!("{}", out.display());
        }
    }
}
