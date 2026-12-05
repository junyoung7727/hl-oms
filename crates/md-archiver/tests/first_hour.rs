//! Open files of an hour before the seal's first hour (F7) do not make a
//! date wait (ADR-041): the first hour is the earliest hour with a seal log.

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use common::lake::golden_lake;
use md_archiver::build::Settings;
use md_archiver::run::{FreeBytes, RunArgs, RunReport, run};
use serde_json::json;

const NOW: i64 = 1_767_999_000_000_000_000;

fn args(lake: &Path) -> RunArgs {
    let free: FreeBytes = Arc::new(|_: &Path| Ok(u64::MAX / 2));
    RunArgs {
        lake: lake.to_path_buf(),
        venue: "bybit".into(),
        settings: Settings::default(),
        rebuild: None,
        retain_l1_days: None,
        disk_floor_bytes: 1,
        now_ns: NOW,
        free,
        vm: None,
    }
}

/// A done seal log of `date` `hour`, as the seal writes it.
fn seal_log(lake: &Path, date: &str, hour: u8) {
    let dir = lake.join(format!("crypto/l0/_seal/venue=bybit/date={date}"));
    fs::create_dir_all(&dir).expect("mkdir");
    let done = json!({"entry": "done", "contract_ver": 1, "venue": "bybit", "date": date,
        "hour": format!("{hour:02}"), "layout": "by_symbol", "attempt": 1, "at_ns": 1,
        "targets": [], "records": 0, "unroutable_records": 0, "live_contexts_max": 0,
        "seconds": 0.0});
    fs::write(
        dir.join(format!("hour={hour:02}.json")),
        format!("{done}\n"),
    )
    .expect("log");
}

/// The seal logs of a seal whose first hour is 2026-01-01T03: every hour
/// from it on of the two golden dates.
fn seal_from_03(lake: &Path) {
    for h in 3..24 {
        seal_log(lake, "2026-01-01", h);
    }
    for h in 0..24 {
        seal_log(lake, "2026-01-02", h);
    }
}

/// An open collector file of `date` `hour`; returns its path and bytes.
fn open_file(lake: &Path, date: &str, hour: u8) -> (PathBuf, Vec<u8>) {
    open_in(lake, date, &format!("hour={hour:02}"))
}

/// An open collector file in the folder `folder` of `date`.
fn open_in(lake: &Path, date: &str, folder: &str) -> (PathBuf, Vec<u8>) {
    let dir = lake.join(format!("crypto/l0/_open/venue=bybit/date={date}/{folder}"));
    fs::create_dir_all(&dir).expect("mkdir");
    let p = dir.join("md1-1767225771000000000-c1.qraw.zst.partial");
    let bytes = format!("open {date} {folder}").into_bytes();
    fs::write(&p, &bytes).expect("open file");
    (p, bytes)
}

fn built(r: &RunReport) -> Vec<&str> {
    r.built.iter().map(|b| b.date.as_str()).collect()
}

fn waiting(r: &RunReport) -> Vec<&str> {
    r.waiting.iter().map(|(d, _)| d.as_str()).collect()
}

#[test]
fn open_files_before_the_first_hour_do_not_block_l1() {
    let dir = common::test_dir("first_hour_builds");
    golden_lake(&dir);
    seal_from_03(&dir);
    open_file(&dir, "2026-01-01", 2);
    let r = run(&args(&dir)).expect("run");
    assert_eq!(built(&r), ["2026-01-01", "2026-01-02", "2026-01-05"]);
    assert!(r.waiting.is_empty(), "{:?}", r.waiting);
}

#[test]
fn the_files_before_the_first_hour_stay() {
    let dir = common::test_dir("first_hour_stay");
    golden_lake(&dir);
    seal_from_03(&dir);
    let (p, bytes) = open_file(&dir, "2026-01-01", 2);
    run(&args(&dir)).expect("run");
    assert_eq!(fs::read(&p).expect("still there"), bytes);
}

#[test]
fn an_open_file_from_the_first_hour_on_still_waits() {
    for hour in [3, 5] {
        let dir = common::test_dir(&format!("first_hour_waits_{hour}"));
        golden_lake(&dir);
        seal_from_03(&dir);
        open_file(&dir, "2026-01-01", 2);
        open_file(&dir, "2026-01-01", hour);
        let r = run(&args(&dir)).expect("run");
        assert_eq!(built(&r), ["2026-01-05"], "hour {hour}");
        assert_eq!(waiting(&r), ["2026-01-01", "2026-01-02"], "hour {hour}");
        assert!(
            r.waiting[0].1.contains(&format!("hour={hour:02}")),
            "{:?}",
            r.waiting
        );
    }
}

#[test]
fn a_date_wholly_before_the_first_hour_does_not_block() {
    let dir = common::test_dir("first_hour_date_before");
    golden_lake(&dir);
    seal_from_03(&dir);
    let (p, bytes) = open_file(&dir, "2025-12-31", 23);
    let r = run(&args(&dir)).expect("run");
    assert_eq!(built(&r), ["2026-01-01", "2026-01-02", "2026-01-05"]);
    assert!(r.waiting.is_empty(), "{:?}", r.waiting);
    assert_eq!(fs::read(&p).expect("still there"), bytes);
}

#[test]
fn without_a_seal_log_every_open_file_waits() {
    let dir = common::test_dir("first_hour_no_log");
    golden_lake(&dir);
    open_file(&dir, "2026-01-01", 2);
    let r = run(&args(&dir)).expect("run");
    assert_eq!(built(&r), ["2026-01-05"]);
    assert_eq!(waiting(&r), ["2026-01-01", "2026-01-02"]);
}

#[test]
fn an_open_file_in_a_misnamed_hour_folder_still_waits() {
    for folder in ["hour=2", "hour=-1", "02"] {
        let dir = common::test_dir("first_hour_misnamed");
        golden_lake(&dir);
        seal_from_03(&dir);
        open_in(&dir, "2026-01-01", folder);
        let r = run(&args(&dir)).expect("run");
        assert_eq!(waiting(&r), ["2026-01-01", "2026-01-02"], "{folder}");
    }
}
