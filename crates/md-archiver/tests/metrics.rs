//! The content metrics of each built date and of the run (ADR-046), pushed
//! to a loopback fake VictoriaMetrics.

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use common::lake::golden_lake;
use common::synth::{SEC_NS, Synth, book_frame, ws};
use http_fake::{Answer, FakeHttp, dead_addr};
use lake_dag::{Job, Task};
use md_archiver::build::Settings;
use md_archiver::commit::{gap_path, l1_files};
use md_archiver::metrics::{IMPORT_PATH, Retry, Vm, pending_path, read_pending, write_pending};
use md_archiver::run::{RunArgs, run};
use md_archiver::table::Table;
use md_lake::time::date_start;
use serde_json::json;

const NOW: i64 = 1_767_999_000_000_000_000;
const NOW_MS: i64 = 1_767_999_000_000;

/// Two attempts close together: the failure tests stay short.
const QUICK: Retry = Retry {
    attempts: 2,
    pause: Duration::from_millis(10),
    per_try: Duration::from_secs(2),
    total: Duration::from_secs(5),
};

fn args(lake: &Path, vm: Option<SocketAddr>) -> RunArgs {
    RunArgs {
        lake: lake.to_path_buf(),
        venue: "bybit".into(),
        settings: Settings::default(),
        rebuild: None,
        retain_l1_days: None,
        disk_floor_bytes: 1,
        now_ns: NOW,
        free: Arc::new(|_: &Path| Ok(u64::MAX / 2)),
        vm: vm.map(|addr| Vm { addr, retry: QUICK }),
    }
}

fn vm_ok() -> FakeHttp {
    FakeHttp::start(Answer::Reply(204, String::new()))
}

/// One sample line: name, labels, value, timestamp (ms).
#[derive(Debug, Clone, PartialEq)]
struct Sample {
    name: String,
    labels: BTreeMap<String, String>,
    value: f64,
    ms: i64,
}

/// The text-format lines of a body (label values without escapes).
fn parse(body: &str) -> Vec<Sample> {
    body.lines()
        .map(|l| {
            let (name, rest) = l.split_once('{').expect("labels");
            let (labels, rest) = rest.split_once("} ").expect("end of labels");
            let (v, ms) = rest.split_once(' ').expect("value and time");
            Sample {
                name: name.to_string(),
                labels: labels
                    .split(',')
                    .map(|kv| {
                        let (k, v) = kv.split_once('=').expect("k=v");
                        (k.to_string(), v.trim_matches('"').to_string())
                    })
                    .collect(),
                value: v.parse().expect("value"),
                ms: ms.parse().expect("ms"),
            }
        })
        .collect()
}

/// The batches the fake took, without the task results.
fn batches(vm: &FakeHttp) -> Vec<Vec<Sample>> {
    let mut all = all_batches(vm);
    all.retain(|b| !b.iter().any(|x| x.name.starts_with("lake_task_")));
    all
}

/// Every batch the fake took, each request checked as an import.
fn all_batches(vm: &FakeHttp) -> Vec<Vec<Sample>> {
    vm.requests()
        .iter()
        .map(|r| {
            assert_eq!(r.method, "POST");
            assert_eq!(r.path(), IMPORT_PATH);
            assert_eq!(r.header("content-type"), Some("text/plain"));
            parse(&r.body_str())
        })
        .collect()
}

/// The value of the one sample `name` with `labels` (besides `venue`).
fn value(s: &[Sample], name: &str, labels: &[(&str, &str)]) -> f64 {
    let want: BTreeMap<String, String> = std::iter::once(("venue", "bybit"))
        .chain(labels.iter().copied())
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    let found: Vec<&Sample> = s
        .iter()
        .filter(|x| x.name == name && x.labels == want)
        .collect();
    assert_eq!(found.len(), 1, "{name} {labels:?} in {s:#?}");
    found[0].value
}

fn names(s: &[Sample]) -> Vec<&str> {
    let mut n: Vec<&str> = s.iter().map(|x| x.name.as_str()).collect();
    n.sort_unstable();
    n.dedup();
    n
}

const D: &str = "2026-02-02";
/// 2026-02-03T00:00:00Z − 1 ms.
const D_END_MS: i64 = 1_770_076_799_999;
const S: i64 = 1_770_000_000_000_000_000;

fn t0() -> i64 {
    date_start(D).expect("date")
}

/// A trade frame of BTCUSDT with one price per id (tick 0.10).
fn trades(t: i64, ids: &[(&str, &str)]) -> Vec<u8> {
    let data: Vec<_> = ids
        .iter()
        .map(|(id, p)| {
            json!({"T": t / 1_000_000 - 2, "s": "BTCUSDT", "S": "Buy", "v": "0.001", "p": p,
                   "L": "PlusTick", "i": id, "BT": false, "seq": 7})
        })
        .collect();
    json!({"topic": "publicTrade.BTCUSDT", "type": "snapshot", "ts": t / 1_000_000, "data": data})
        .to_string()
        .into_bytes()
}

/// One date: trades on two connections (two repeated, dropped), and a book
/// that is crossed after three of the five rows of its followed connection
/// (one of them a snapshot).
fn fixture(lake: &Path) {
    let mut s = Synth::default();
    s.instruments(S, t0() + 100_000_000);
    let at = |k: i64| t0() + k * SEC_NS;
    let mut recs = vec![
        ws(at(1), 1, 1, trades(at(1), &[("t1", "41900.0")])),
        ws(at(2), 1, 2, trades(at(2), &[("t2", "42000.0")])),
        ws(at(3), 1, 3, trades(at(3), &[("t3", "42100.0")])),
        ws(at(4), 1, 4, trades(at(4), &[("t4", "42000.0")])),
        ws(at(5), 1, 5, trades(at(5), &[("t5", "42050.0")])),
    ];
    // Connection 2 opens at 00:00:03.5 and repeats t3 and t4 (later).
    recs.push(ws(
        at(3) + 500_000_000,
        2,
        1,
        trades(at(3), &[("t3", "42100.0")]),
    ));
    recs.push(ws(
        at(4) + 500_000_000,
        2,
        2,
        trades(at(4), &[("t4", "42000.0"), ("t6", "42200.0")]),
    ));
    recs.sort_by_key(|r| (r.recv_ns, r.conn_id));
    s.topic("publicTrade", S, recs);
    let book = vec![
        ws(
            at(10),
            1,
            1,
            book_frame("snapshot", at(10), 1, &[(4200, 1000)], &[(4201, 1000)]),
        ),
        // Bid 420.2 over ask 420.1: crossed.
        ws(
            at(20),
            1,
            2,
            book_frame("delta", at(20), 2, &[(4202, 1000)], &[]),
        ),
        // Connection 2 has no snapshot: its row does not change the book,
        // which stays crossed, and is not counted again.
        ws(
            at(25),
            2,
            3,
            book_frame("delta", at(25), 9, &[(4100, 1000)], &[]),
        ),
        // Ask 420.1 gone, 420.3 best: not crossed.
        ws(
            at(30),
            1,
            3,
            book_frame("delta", at(30), 3, &[], &[(4201, 0), (4203, 1000)]),
        ),
        // Ask 420.2 = bid 420.2: crossed.
        ws(
            at(40),
            1,
            4,
            book_frame("delta", at(40), 4, &[], &[(4202, 500)]),
        ),
        // A new snapshot, bid 420.6 over ask 420.5: crossed.
        ws(
            at(50),
            1,
            5,
            book_frame("snapshot", at(50), 5, &[(4206, 1000)], &[(4205, 1000)]),
        ),
    ];
    s.topic("orderbook.50", S, book);
    s.write(lake);
}

/// On-disk bytes of the L0 files of `d`, by channel (`_session` for
/// session files).
fn l0_bytes(lake: &Path, d: &str) -> BTreeMap<String, f64> {
    fn walk(p: &Path, out: &mut Vec<PathBuf>) {
        for e in fs::read_dir(p).expect("read_dir") {
            let p = e.expect("entry").path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.to_string_lossy().ends_with(".qraw.zst") {
                out.push(p);
            }
        }
    }
    let mut files = Vec::new();
    walk(&lake.join("crypto/l0/venue=bybit"), &mut files);
    let mut out = BTreeMap::new();
    for f in files {
        let s = f.to_string_lossy().to_string();
        if !s.contains(&format!("/date={d}/")) {
            continue;
        }
        let channel = s
            .split('/')
            .find_map(|p| p.strip_prefix("channel="))
            .unwrap_or("_session")
            .to_string();
        *out.entry(channel).or_insert(0.0) += fs::metadata(&f).expect("meta").len() as f64;
    }
    out
}

#[test]
fn a_built_date_is_pushed_at_its_end_with_its_content() {
    let dir = common::test_dir("metrics_fixture");
    fixture(&dir);
    let vm = vm_ok();
    let r = run(&args(&dir, Some(vm.addr()))).expect("run");
    assert_eq!(r.built.len(), 1);
    let b = batches(&vm);
    assert_eq!(b.len(), 2, "the date, then the run");
    let day = &b[0];
    assert!(day.iter().all(|s| s.ms == D_END_MS), "end of the date");
    assert_eq!(
        names(day),
        [
            "lake_l0_date_bytes",
            "lake_l1_crossed_book_rows",
            "lake_l1_dup_rows",
            "lake_l1_gap_rows",
            "lake_l1_rows",
            "lake_l1_trade_px_range_bp",
            "lake_l1_trades",
            "lake_l1_unattributed_trade_drops",
        ]
    );
    // Rows per table, as read back from the committed files.
    let mut rows: BTreeMap<String, f64> = BTreeMap::new();
    let mut kinds: BTreeMap<String, f64> = BTreeMap::new();
    for p in l1_files(&dir, "bybit", D).expect("files") {
        let table = p.split('/').nth(2).expect("table").to_string();
        let read = common::read_rows(&dir.join(&p));
        *rows.entry(table.clone()).or_default() += read.len() as f64;
        if table == "gap" {
            for g in read {
                *kinds
                    .entry(g["kind"].as_str().expect("kind").to_string())
                    .or_default() += 1.0;
            }
        }
    }
    for t in ["book_msg", "trade", "ticker", "gap", "instrument"] {
        let want = rows.get(t).copied().unwrap_or(0.0);
        assert_eq!(value(day, "lake_l1_rows", &[("table", t)]), want, "{t}");
    }
    assert_eq!(rows["trade"], 6.0);
    assert_eq!(rows["book_msg"], 6.0);
    // Every kind of the contract, 0 included.
    let gap_kinds: Vec<&Sample> = day
        .iter()
        .filter(|s| s.name == "lake_l1_gap_rows")
        .collect();
    assert_eq!(gap_kinds.len(), 11);
    for s in gap_kinds {
        let k = &s.labels["kind"];
        assert_eq!(s.value, kinds.get(k).copied().unwrap_or(0.0), "{k}");
    }
    assert_eq!(value(day, "lake_l1_gap_rows", &[("kind", "handover")]), 1.0);
    assert_eq!(
        value(day, "lake_l1_gap_rows", &[("kind", "parse_error")]),
        0.0
    );
    // Two trade rows repeated by connection 2, dropped.
    assert_eq!(value(day, "lake_l1_dup_rows", &[("table", "trade")]), 2.0);
    for t in ["book_msg", "ticker", "gap", "instrument"] {
        assert_eq!(value(day, "lake_l1_dup_rows", &[("table", t)]), 0.0, "{t}");
    }
    assert_eq!(value(day, "lake_l1_unattributed_trade_drops", &[]), 0.0);
    let bytes = l0_bytes(&dir, D);
    assert_eq!(
        bytes.keys().collect::<Vec<_>>(),
        ["instruments", "orderbook.50", "publicTrade"]
    );
    for (c, n) in &bytes {
        assert_eq!(
            value(day, "lake_l0_date_bytes", &[("channel", c)]),
            *n,
            "{c}"
        );
    }
    assert_eq!(
        day.iter()
            .filter(|s| s.name == "lake_l0_date_bytes")
            .count(),
        bytes.len()
    );
    // 41900 42000 42000 42050 42100 42200: median 42025, range 300.
    let sym = [("market", "linear"), ("symbol", "BTCUSDT")];
    assert_eq!(value(day, "lake_l1_trades", &sym), 6.0);
    let range = value(day, "lake_l1_trade_px_range_bp", &sym);
    assert!((range - 300.0 / 42025.0 * 10_000.0).abs() < 1e-9, "{range}");
    assert_eq!(value(day, "lake_l1_crossed_book_rows", &[]), 3.0);
    // The run: built through the end of D, nothing waiting, at its time.
    let end = &b[1];
    assert!(end.iter().all(|s| s.ms == NOW_MS));
    assert_eq!(
        names(end),
        ["lake_archiver_waiting_dates", "lake_l1_built_through_ts"]
    );
    assert_eq!(
        value(end, "lake_l1_built_through_ts", &[]),
        (D_END_MS + 1) as f64 / 1000.0
    );
    assert_eq!(value(end, "lake_archiver_waiting_dates", &[]), 0.0);
}

/// 2026-01-01, 2026-01-02 and 2026-01-05 end at these ms.
const GOLDEN_ENDS: [i64; 3] = [1_767_311_999_999, 1_767_398_399_999, 1_767_657_599_999];

#[test]
fn each_golden_date_then_the_run_and_a_rebuild_pushes_the_same() {
    let dir = common::test_dir("metrics_golden");
    golden_lake(&dir);
    let vm = vm_ok();
    let r = run(&args(&dir, Some(vm.addr()))).expect("run");
    let first = batches(&vm);
    assert_eq!(first.len(), 4, "three dates, then the run");
    for ((batch, end), built) in first.iter().zip(GOLDEN_ENDS).zip(&r.built) {
        assert!(batch.iter().all(|s| s.ms == end), "{}", built.date);
        let mut rows: BTreeMap<&str, u64> = BTreeMap::new();
        for f in &built.files {
            *rows.entry(f.table.name()).or_default() += f.rows;
        }
        for (t, n) in rows {
            assert_eq!(value(batch, "lake_l1_rows", &[("table", t)]), n as f64);
        }
    }
    assert_eq!(
        value(&first[3], "lake_l1_built_through_ts", &[]),
        1_767_657_600.0,
        "2026-01-06T00:00:00Z"
    );
    // A rebuild pushes the same samples (the same timestamps).
    let again = vm_ok();
    let mut a = args(&dir, Some(again.addr()));
    a.rebuild = Some(("2026-01-01".into(), "2026-01-05".into()));
    run(&a).expect("rebuild");
    assert_eq!(batches(&again), first);
    // A run with nothing to build still pushes the run's samples.
    let idle = vm_ok();
    let r = run(&args(&dir, Some(idle.addr()))).expect("idle run");
    assert!(r.built.is_empty());
    assert_eq!(batches(&idle), [first[3].clone()]);
}

/// The batches of a clean run of the golden lake: three dates, then the run.
fn clean_golden_batches(name: &str) -> Vec<Vec<Sample>> {
    let clean = common::test_dir(name);
    golden_lake(&clean);
    let vm = vm_ok();
    run(&args(&clean, Some(vm.addr()))).expect("clean run");
    batches(&vm)
}

#[test]
fn a_push_not_taken_keeps_the_commits_and_fails_the_run() {
    let dir = common::test_dir("metrics_refused");
    golden_lake(&dir);
    let refusing = FakeHttp::start(Answer::Reply(500, "{}".into()));
    let e = run(&args(&dir, Some(refusing.addr()))).expect_err("not taken");
    assert_eq!(e.code, 1);
    assert!(e.message.contains("VictoriaMetrics"), "{}", e.message);
    assert!(e.message.contains("2026-01-05"), "{}", e.message);
    // Every date was still built and committed, and each batch tried twice.
    for d in ["2026-01-01", "2026-01-02", "2026-01-05"] {
        assert!(dir.join(gap_path("bybit", d)).exists(), "{d}");
    }
    // Three dates, the task results and the run's samples.
    assert_eq!(refusing.requests().len(), 2 * 5);
    let pending = pending_path(&dir, "bybit");
    assert!(pending.exists(), "the date batches wait in {pending:?}");
    // Nothing listening: the same, and the batches still wait.
    let idle = run(&args(&dir, Some(dead_addr()))).expect_err("down");
    assert_eq!(idle.code, 1);
    assert!(idle.message.contains("2026-01-01"), "{}", idle.message);
    assert!(pending.exists());
    // A plain re-run pushes the waiting batches, byte for byte, before its
    // own: what a run that was taken pushed.
    let again = vm_ok();
    let r = run(&args(&dir, Some(again.addr()))).expect("re-run");
    assert!(r.built.is_empty());
    let clean = clean_golden_batches("metrics_refused_clean");
    assert_eq!(batches(&again), clean);
    assert!(!pending.exists(), "nothing waits any more");
    // A third run pushes no date batch.
    let third = vm_ok();
    run(&args(&dir, Some(third.addr()))).expect("third run");
    assert_eq!(batches(&third), [clean[3].clone()]);
}

#[test]
fn an_early_error_names_the_dates_not_pushed() {
    let dir = common::test_dir("metrics_early_error");
    golden_lake(&dir);
    let refusing = FakeHttp::start(Answer::Reply(500, "{}".into()));
    let mut a = args(&dir, Some(refusing.addr()));
    // Below the floor once 2026-01-01 is committed.
    let first = dir.join(gap_path("bybit", "2026-01-01"));
    a.free = Arc::new(move |_: &Path| Ok(if first.exists() { 0 } else { u64::MAX / 2 }));
    let e = run(&a).expect_err("disk floor");
    assert_eq!(e.code, 1);
    assert!(e.message.contains("below the floor"), "{}", e.message);
    assert!(e.message.contains("VictoriaMetrics"), "{}", e.message);
    assert!(e.message.contains("2026-01-01"), "{}", e.message);
    // The next run pushes 2026-01-01 first, then builds the rest.
    let vm = vm_ok();
    run(&args(&dir, Some(vm.addr()))).expect("re-run");
    assert_eq!(
        batches(&vm),
        clean_golden_batches("metrics_early_error_clean")
    );
}

#[test]
fn a_pending_file_that_cannot_be_read_is_left_and_fails_the_run() {
    let dir = common::test_dir("metrics_pending_bad");
    golden_lake(&dir);
    let pending = pending_path(&dir, "bybit");
    fs::create_dir_all(pending.parent().expect("parent")).expect("mkdir");
    fs::write(&pending, "not a batch 1\n").expect("write");
    let vm = vm_ok();
    let e = run(&args(&dir, Some(vm.addr()))).expect_err("bad pending file");
    assert_eq!(e.code, 1);
    assert!(e.message.contains("metrics-pending"), "{}", e.message);
    assert_eq!(
        fs::read_to_string(&pending).expect("read"),
        "not a batch 1\n"
    );
    // The dates were built and pushed all the same.
    assert_eq!(
        batches(&vm),
        clean_golden_batches("metrics_pending_bad_clean")
    );
}

#[test]
fn the_pending_file_holds_the_batches_as_written() {
    let dir = common::test_dir("metrics_pending_file");
    let p = dir.join("pending");
    assert!(read_pending(&p).expect("no file").is_empty());
    let batches: BTreeMap<String, String> = [
        ("2026-01-01", "a{venue=\"bybit\"} 1 1767311999999\n"),
        (
            "2026-01-02",
            "a{venue=\"bybit\"} 2 1767398399999\nb{venue=\"bybit\"} 3 1767398399999\n",
        ),
    ]
    .into_iter()
    .map(|(d, b)| (d.to_string(), b.to_string()))
    .collect();
    write_pending(&p, &batches).expect("write");
    assert_eq!(read_pending(&p).expect("read"), batches);
    write_pending(&p, &BTreeMap::new()).expect("empty");
    assert!(!p.exists(), "no batch left: no file");
    for bad in [
        "a 1 2\n",
        "# md-archiver date 2026-13-01\na 1 2\n",
        "# md-archiver date 2026-01-01\n# md-archiver date 2026-01-01\n",
        "# md-archiver date 2026-01-01\na 1 2",
    ] {
        fs::write(&p, bad).expect("write");
        assert!(read_pending(&p).is_err(), "{bad:?}");
    }
}

#[test]
fn the_waiting_dates_are_those_sealed_and_not_built() {
    // Today open: not sealed, not counted.
    let dir = common::test_dir("metrics_waiting_open");
    golden_lake(&dir);
    let open = dir.join("crypto/l0/_open/venue=bybit/date=2026-01-06/hour=00");
    fs::create_dir_all(&open).expect("mkdir");
    fs::write(open.join("md1-1-c1.qraw.zst.partial"), b"x").expect("w");
    let vm = vm_ok();
    let r = run(&args(&dir, Some(vm.addr()))).expect("run");
    assert_eq!(r.waiting.len(), 1, "2026-01-06 waits for its seal");
    let b = batches(&vm);
    assert_eq!(value(&b[3], "lake_archiver_waiting_dates", &[]), 0.0);
    // 2026-01-01 not sealed: 2026-01-02 is sealed and waits for it.
    let dir = common::test_dir("metrics_waiting_prev");
    golden_lake(&dir);
    fs::write(
        dir.join("crypto/l0/venue=bybit/market=linear/channel=orderbook.50/date=2026-01-01/ETHUSDT.qraw.zst.partial"),
        b"x",
    )
    .expect("partial");
    let vm = vm_ok();
    let r = run(&args(&dir, Some(vm.addr()))).expect("run");
    assert_eq!(r.built.len(), 1);
    let b = batches(&vm);
    assert_eq!(value(&b[1], "lake_archiver_waiting_dates", &[]), 1.0);
}

#[test]
fn without_vm_nothing_is_pushed() {
    let dir = common::test_dir("metrics_none");
    golden_lake(&dir);
    let vm = vm_ok();
    let r = run(&args(&dir, None)).expect("run");
    assert_eq!(r.built.len(), 3);
    assert!(vm.requests().is_empty());
}

fn cli(lake: &Path, extra: &[&str]) -> i32 {
    let mut c = Command::new(env!("CARGO_BIN_EXE_md-archiver"));
    c.arg("run")
        .arg("--lake")
        .arg(lake)
        .args(["--venue", "bybit", "--disk-floor-bytes", "1"])
        .args(extra);
    c.output().expect("run").status.code().expect("code")
}

#[test]
fn the_cli_pushes_to_a_loopback_vm_only() {
    let dir = common::test_dir("metrics_cli");
    golden_lake(&dir);
    for bad in ["10.0.0.1:8428", "localhost:8428", "127.0.0.1"] {
        assert_eq!(cli(&dir, &["--vm", bad]), 2, "{bad}");
    }
    assert!(
        !dir.join("crypto/l1").exists(),
        "a refused run writes nothing"
    );
    let vm = vm_ok();
    let addr = vm.addr().to_string();
    assert_eq!(cli(&dir, &["--vm", &addr, "--now-ns", &NOW.to_string()]), 0);
    let b = batches(&vm);
    assert_eq!(b.len(), 4);
    assert!(b[3].iter().all(|s| s.ms == NOW_MS));
    assert_eq!(cli(&dir, &[]), 0, "no --vm: nothing to push");
    // The four batches and the task results.
    assert_eq!(vm.requests().len(), 5);
}

/// `(task, state, value)` of the one batch of task results.
fn task_results(vm: &FakeHttp) -> Vec<(Task, u8, Option<f64>)> {
    let all = all_batches(vm);
    let found: Vec<&Vec<Sample>> = all
        .iter()
        .filter(|b| b.iter().any(|x| x.name.starts_with("lake_task_")))
        .collect();
    let [b] = found[..] else {
        panic!("{} batches of task results", found.len())
    };
    Task::ALL
        .into_iter()
        .filter(|t| t.job() == Job::Archiver)
        .map(|t| {
            let has = b
                .iter()
                .any(|x| x.name == "lake_task_value" && x.labels["task"] == t.id());
            (
                t,
                value(b, "lake_task_state", &[("task", t.id())]) as u8,
                has.then(|| value(b, "lake_task_value", &[("task", t.id())])),
            )
        })
        .collect()
}

#[test]
fn a_built_date_records_its_five_tasks_with_their_rows() {
    let lake = common::test_dir("metrics_tasks");
    fixture(&lake);
    let vm = vm_ok();
    let a = args(&lake, Some(vm.addr()));
    let report = run(&a).expect("run");
    let rows = |t: Table| -> f64 {
        let of = report.built[0].files.iter().filter(|f| f.table == t);
        of.map(|f| f.rows).sum::<u64>() as f64
    };
    assert!(rows(Table::Trade) > 0.0);
    assert_eq!(
        task_results(&vm),
        [
            (Task::ScaleUnits, 0, Some(rows(Table::Instrument))),
            (Task::CheckpointState, 0, Some(rows(Table::BookMsg))),
            (Task::DedupEvents, 0, Some(rows(Table::Trade))),
            (Task::SparseUpdate, 0, Some(rows(Table::Ticker))),
            (Task::CommitGaps, 0, Some(rows(Table::Gap))),
        ]
    );
    // The drawn order is the real one: a task starts after those it follows.
    let order = a.settings.tasks.order();
    let at = |t: Task| order.iter().position(|o| *o == t);
    for t in &order {
        for before in t.after().iter().filter(|b| b.job() == Job::Archiver) {
            assert!(at(*before).is_none_or(|b| Some(b) < at(*t)), "{t:?} in {order:?}");
        }
    }
    // Results that were not taken wait for the next run, which has nothing
    // to build itself.
    let late = common::test_dir("metrics_tasks_late");
    fixture(&late);
    run(&args(&late, Some(dead_addr()))).expect_err("down");
    let next = vm_ok();
    assert!(run(&args(&late, Some(next.addr()))).expect("next").built.is_empty());
    assert_eq!(task_results(&next), task_results(&vm));
    assert!(!pending_path(&late, "bybit").exists());
    // A run with nothing to build leaves the last results as they are.
    let vm = vm_ok();
    run(&args(&lake, Some(vm.addr()))).expect("run");
    assert_eq!(all_batches(&vm).len(), batches(&vm).len());
}

#[test]
fn a_failed_build_names_one_task_and_skips_the_rest() {
    // The disk falls below the floor at the n-th look, for every n until
    // the build passes: each stop is in one task.
    let mut failed = Vec::new();
    for n in 1.. {
        let lake = common::test_dir(&format!("metrics_task_fail_{n}"));
        fixture(&lake);
        let vm = vm_ok();
        let mut a = args(&lake, Some(vm.addr()));
        a.settings.threads = 1;
        let looks = Arc::new(AtomicUsize::new(0));
        a.free = Arc::new(move |_: &Path| {
            let low = looks.fetch_add(1, Ordering::SeqCst) >= n;
            Ok(if low { 0 } else { u64::MAX / 2 })
        });
        if run(&a).is_ok() {
            break;
        }
        let r = task_results(&vm);
        let bad: Vec<Task> = r.iter().filter(|x| x.1 == 3).map(|x| x.0).collect();
        assert_eq!(bad.len(), 1, "look {n}: {r:?}");
        let commit = r[4];
        assert_eq!((commit.0, commit.1), (Task::CommitGaps, 1), "look {n}: {r:?}");
        assert!(r.iter().all(|x| x.1 == 0 || x.2.is_none()), "look {n}: {r:?}");
        failed.extend(bad);
    }
    failed.dedup();
    assert_eq!(
        failed,
        [Task::CheckpointState, Task::DedupEvents, Task::ScaleUnits]
    );
}
