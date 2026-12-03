//! daily-job-alert (ADR-043). Alertmanager is a loopback `http-fake`; the
//! unit state that `systemctl show` would print is given to `run`. No test
//! opens a non-loopback socket or runs systemctl.

#![allow(clippy::unwrap_used)]

use std::cell::RefCell;
use std::process::Command;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use daily_job_alert::{ALERTS_PATH, Failure, Retry, run};
use http_fake::{Answer, FakeHttp, Request, dead_addr};
use serde_json::{Value, json};

/// 2026-12-03T01:10:05.250Z on the wall clock.
fn now() -> SystemTime {
    UNIX_EPOCH + Duration::from_millis(1_796_260_205_250)
}
const NOW: &str = "2026-12-03T01:10:05.250Z";
/// `NOW` + 26 h.
const NOW_PLUS_26H: &str = "2026-12-04T03:10:05.250Z";

const FAILED: &str = "Result=exit-code\nExecMainStatus=3\n";

fn quick() -> Retry {
    Retry {
        attempts: 3,
        pause: Duration::from_millis(10),
        per_try: Duration::from_secs(2),
        total: Duration::from_secs(10),
    }
}

fn args(am: &str, mode: &str, unit: &str) -> Vec<String> {
    ["--alertmanager", am, mode, unit]
        .iter()
        .map(ToString::to_string)
        .collect()
}

/// Runs the handler against `fake`; returns its result and the units that
/// `systemctl show` was asked about.
fn handle(
    fake: &FakeHttp,
    mode: &str,
    unit: &str,
    show: Option<&str>,
) -> (Result<(), Failure>, Vec<String>) {
    let asked = RefCell::new(Vec::new());
    let r = run(
        &args(&fake.addr().to_string(), mode, unit),
        |u: &str| {
            asked.borrow_mut().push(u.to_string());
            show.map(str::to_string)
        },
        now(),
        &quick(),
    );
    (r, asked.into_inner())
}

/// The one alert of the one request.
fn alert(reqs: &[Request]) -> Value {
    assert_eq!(reqs.len(), 1, "{reqs:?}");
    let r = &reqs[0];
    assert_eq!(r.method, "POST");
    assert_eq!(r.target, ALERTS_PATH);
    assert_eq!(r.header("content-type"), Some("application/json"));
    let v: Value = serde_json::from_slice(&r.body).unwrap();
    let list = v.as_array().unwrap();
    assert_eq!(list.len(), 1, "{v}");
    list[0].clone()
}

fn summary(a: &Value) -> String {
    a["annotations"]["summary"].as_str().unwrap().to_string()
}

fn ok_fake() -> FakeHttp {
    FakeHttp::start(Answer::Reply(200, String::new()))
}

#[test]
fn a_failed_venue_job_posts_daily_job_failed_with_its_venue() {
    let fake = ok_fake();
    let (r, asked) = handle(&fake, "fire", "md-archiver@bybit.service", Some(FAILED));
    assert_eq!(r, Ok(()));
    assert_eq!(asked, ["md-archiver@bybit.service"]);
    let a = alert(&fake.requests());
    assert_eq!(
        a["labels"],
        json!({
            "alertname": "DailyJobFailed",
            "severity": "P2",
            "unit": "md-archiver@bybit.service",
            "venue": "bybit",
        })
    );
    assert_eq!(a["startsAt"], NOW);
    assert_eq!(a["endsAt"], NOW_PLUS_26H);
    let s = summary(&a);
    for want in [
        "md-archiver@bybit.service",
        "Result=exit-code",
        "종료 코드 3",
        "journalctl -u md-archiver@bybit.service",
        // The archiver's next step: §4's manual run with a higher cap.
        "§4",
        "MemoryMax",
    ] {
        assert!(s.contains(want), "{want:?} not in {s:?}");
    }
    assert_eq!(a.as_object().unwrap().len(), 4, "{a}");
}

#[test]
fn each_venue_template_gets_its_venue_label() {
    for (unit, venue) in [
        ("md-lake-seal@bybit.service", "bybit"),
        ("crypto-lake-audit@hyper_liquid-2.service", "hyper_liquid-2"),
        ("md-archiver@x.service", "x"),
    ] {
        let fake = ok_fake();
        let (r, _) = handle(&fake, "fire", unit, Some(FAILED));
        assert_eq!(r, Ok(()), "{unit}");
        let a = alert(&fake.requests());
        assert_eq!(a["labels"]["venue"], venue, "{unit}");
        assert_eq!(a["labels"]["unit"], unit);
        let s = summary(&a);
        assert!(s.contains(&format!("journalctl -u {unit}")), "{s}");
        // Only the archiver's step names the higher cap.
        assert_eq!(
            s.contains("MemoryMax"),
            unit.starts_with("md-archiver@"),
            "{s}"
        );
    }
}

#[test]
fn a_failed_export_posts_without_a_venue_label() {
    let fake = ok_fake();
    let (r, _) = handle(
        &fake,
        "fire",
        "oms-export.service",
        Some("Result=exit-code\nExecMainStatus=1\n"),
    );
    assert_eq!(r, Ok(()));
    let a = alert(&fake.requests());
    assert_eq!(
        a["labels"],
        json!({
            "alertname": "DailyJobFailed",
            "severity": "P2",
            "unit": "oms-export.service",
        })
    );
    assert_eq!(a["startsAt"], NOW);
    assert_eq!(a["endsAt"], NOW_PLUS_26H);
    let s = summary(&a);
    assert!(s.contains("종료 코드 1"), "{s}");
    assert!(s.contains("journalctl -u oms-export.service"), "{s}");
}

#[test]
fn a_kill_or_timeout_is_named_by_its_result() {
    let fake = ok_fake();
    let (r, _) = handle(
        &fake,
        "fire",
        "md-archiver@bybit.service",
        Some("ExecMainStatus=9\nResult=oom-kill\n"),
    );
    assert_eq!(r, Ok(()));
    let s = summary(&alert(&fake.requests()));
    // Not an exit code: after a kill `ExecMainStatus` may be the signal.
    assert!(
        s.contains("Result=oom-kill, ExecMainStatus=9") && !s.contains("종료 코드"),
        "{s}"
    );
}

#[test]
fn a_failure_whose_result_is_still_success_says_the_job_did_not_run() {
    // A failed dependency (e.g. a mount) starts the handler without a run:
    // the unit keeps the last run's `Result=success`.
    let fake = ok_fake();
    let (r, _) = handle(
        &fake,
        "fire",
        "oms-export.service",
        Some("Result=success\nExecMainStatus=0\n"),
    );
    assert_eq!(r, Ok(()));
    let s = summary(&alert(&fake.requests()));
    assert!(s.contains("작업이 돌지 못함"), "{s}");
    assert!(s.contains("systemctl status oms-export.service"), "{s}");
    assert!(!s.contains("종료 코드 0"), "{s}");
}

#[test]
fn an_unreadable_unit_state_still_posts_the_alert() {
    for show in [
        None,
        Some(""),
        Some("Result=exit-code\n"),
        Some("Result=exit\"code\nExecMainStatus=3\n"),
        Some("Result=exit-code\nExecMainStatus=3x\n"),
        Some("Result=Exit-Code\nExecMainStatus=3\n"),
    ] {
        let fake = ok_fake();
        let (r, _) = handle(&fake, "fire", "md-lake-seal@bybit.service", show);
        assert_eq!(r, Ok(()), "{show:?}");
        let a = alert(&fake.requests());
        assert_eq!(a["labels"]["alertname"], "DailyJobFailed");
        assert_eq!(a["endsAt"], NOW_PLUS_26H);
        let s = summary(&a);
        assert!(s.contains("읽지 못함"), "{show:?}: {s}");
        assert!(!s.contains('"'), "{show:?}: {s}");
    }
}

#[test]
fn a_resolve_posts_the_same_labels_ending_now() {
    let fake = ok_fake();
    let (r, _) = handle(
        &fake,
        "fire",
        "crypto-lake-audit@bybit.service",
        Some(FAILED),
    );
    assert_eq!(r, Ok(()));
    let fired = alert(&fake.requests());

    let fake = ok_fake();
    let (r, asked) = handle(&fake, "resolve", "crypto-lake-audit@bybit.service", None);
    assert_eq!(r, Ok(()));
    // The resolve reads no unit state.
    assert!(asked.is_empty(), "{asked:?}");
    let a = alert(&fake.requests());
    assert_eq!(a["labels"], fired["labels"]);
    // endsAt ≤ now: Alertmanager reads the alert as resolved.
    assert_eq!(a["endsAt"], NOW);
    assert_eq!(a["startsAt"], NOW);
    assert!(summary(&a).contains("crypto-lake-audit@bybit.service"));

    let fake = ok_fake();
    let (r, _) = handle(&fake, "resolve", "oms-export.service", None);
    assert_eq!(r, Ok(()));
    let a = alert(&fake.requests());
    assert_eq!(a["labels"].as_object().unwrap().len(), 3);
    assert_eq!(a["endsAt"], NOW);
}

#[test]
fn a_bad_unit_name_posts_nothing_and_is_refused() {
    for unit in [
        "",
        "md-collector@bybit.service",
        "oms-node.service",
        "watcher.service",
        "oms-export",
        "oms-export@bybit.service",
        "md-archiver@.service",
        "md-archiver@bybit",
        "md-archiver@bybit.timer",
        "md-archiver@Bybit.service",
        "md-archiver@by bit.service",
        "md-archiver@by\"bit.service",
        "md-archiver@by\nbit.service",
        "md-archiver@by/bit.service",
        "md-archiver@bybit@x.service",
        "md-archiver@bybit.service.service",
        "../md-archiver@bybit.service",
        "daily-job-alert@md-archiver@bybit.service.service",
        "md-archivers@bybit.service",
        "xmd-archiver@bybit.service",
    ] {
        for mode in ["fire", "resolve"] {
            let fake = ok_fake();
            let (r, asked) = handle(&fake, mode, unit, Some(FAILED));
            assert!(
                matches!(r, Err(Failure::Refused(_))),
                "{unit:?} {mode}: {r:?}"
            );
            assert!(asked.is_empty(), "{unit:?}");
            std::thread::sleep(Duration::from_millis(20));
            assert!(fake.requests().is_empty(), "{unit:?} {mode}");
        }
    }
}

#[test]
fn only_a_loopback_alertmanager_and_known_modes_are_accepted() {
    let fake = ok_fake();
    let unit = "md-archiver@bybit.service";
    let port = fake.addr().port();
    for a in [
        vec![
            "--alertmanager".to_string(),
            format!("10.0.0.1:{port}"),
            "fire".into(),
            unit.into(),
        ],
        vec![
            "--alertmanager".to_string(),
            format!("0.0.0.0:{port}"),
            "fire".into(),
            unit.into(),
        ],
        vec![
            "--alertmanager".to_string(),
            format!("localhost:{port}"),
            "fire".into(),
            unit.into(),
        ],
        vec![
            "--alertmanager".to_string(),
            format!("http://127.0.0.1:{port}"),
            "fire".into(),
            unit.into(),
        ],
        vec![
            "--alertmanager".to_string(),
            "127.0.0.1".into(),
            "fire".into(),
            unit.into(),
        ],
        args(&fake.addr().to_string(), "fail", unit),
        args(&fake.addr().to_string(), "", unit),
        vec![
            "--alertmanager".to_string(),
            fake.addr().to_string(),
            "fire".into(),
        ],
        vec![
            "--alertmanager".to_string(),
            fake.addr().to_string(),
            "fire".into(),
            unit.into(),
            unit.into(),
        ],
        vec![
            "--am".to_string(),
            fake.addr().to_string(),
            "fire".into(),
            unit.into(),
        ],
        vec![],
    ] {
        let r = run(&a, |_: &str| Some(FAILED.to_string()), now(), &quick());
        assert!(matches!(r, Err(Failure::Refused(_))), "{a:?}: {r:?}");
    }
    std::thread::sleep(Duration::from_millis(20));
    assert!(fake.requests().is_empty());
    // Other spellings of loopback pass.
    for addr in [format!("127.0.0.1:{port}"), format!("[::1]:{port}")] {
        if addr.starts_with('[') && std::net::TcpListener::bind("[::1]:0").is_err() {
            continue;
        }
        let r = run(
            &args(&addr, "resolve", unit),
            |_: &str| None,
            now(),
            &quick(),
        );
        if addr.starts_with('[') {
            // The fake listens on 127.0.0.1 only: accepted, then not reached.
            assert!(matches!(r, Err(Failure::NotPosted(_))), "{addr}: {r:?}");
        } else {
            assert_eq!(r, Ok(()), "{addr}");
        }
    }
}

#[test]
fn alertmanager_errors_are_retried_a_bounded_number_of_times_then_fail() {
    // Non-2xx every time: exactly `attempts` posts, then a failure.
    for status in [500, 503, 400, 302] {
        let fake = FakeHttp::start(Answer::Reply(status, String::new()));
        let (r, _) = handle(&fake, "fire", "md-archiver@bybit.service", Some(FAILED));
        assert!(matches!(r, Err(Failure::NotPosted(_))), "{status}: {r:?}");
        assert_eq!(fake.requests().len(), 3, "{status}");
    }
    // A later 2xx ends the retries.
    let fake = FakeHttp::start(Answer::Reply(200, String::new()));
    fake.script([Answer::Reply(503, String::new()), Answer::Close]);
    let (r, _) = handle(&fake, "fire", "md-archiver@bybit.service", Some(FAILED));
    assert_eq!(r, Ok(()));
    let reqs = fake.requests();
    assert_eq!(reqs.len(), 3);
    // Each retry posts the same alert.
    assert!(reqs.iter().all(|q| q.body == reqs[0].body));
    // 202 is a 2xx too.
    let fake = FakeHttp::start(Answer::Reply(202, String::new()));
    let (r, _) = handle(&fake, "resolve", "oms-export.service", None);
    assert_eq!(r, Ok(()));
}

#[test]
fn a_down_or_hung_alertmanager_ends_within_the_total_bound() {
    let slow = Retry {
        attempts: 3,
        pause: Duration::from_millis(20),
        // Longer than the total: each attempt ends with the total.
        per_try: Duration::from_secs(5),
        total: Duration::from_millis(400),
    };
    // Refused: nothing listens.
    let dead = dead_addr().to_string();
    let t = Instant::now();
    let r = run(
        &args(&dead, "resolve", "oms-export.service"),
        |_: &str| None,
        now(),
        &slow,
    );
    assert!(matches!(r, Err(Failure::NotPosted(_))), "{r:?}");
    assert!(
        t.elapsed() < Duration::from_millis(1500),
        "{:?}",
        t.elapsed()
    );
    // Hung: the request is read and never answered.
    let fake = FakeHttp::start(Answer::Hang);
    let t = Instant::now();
    let r = run(
        &args(&fake.addr().to_string(), "resolve", "oms-export.service"),
        |_: &str| None,
        now(),
        &slow,
    );
    assert!(matches!(r, Err(Failure::NotPosted(_))), "{r:?}");
    assert!(
        t.elapsed() < Duration::from_millis(1500),
        "{:?}",
        t.elapsed()
    );
    let n = fake.requests().len();
    assert!((1..=3).contains(&n), "{n}");
}

#[test]
fn the_default_retry_fits_the_handler_units_start_timeout() {
    let d = Retry::DEFAULT;
    assert!(d.attempts >= 2);
    assert!(d.per_try <= d.total);
    // daily-job-alert@.service: TimeoutStartSec=90 covers systemctl show
    // (D-Bus's 25 s) and the posts.
    assert!(d.total + Duration::from_secs(25) < Duration::from_secs(90));
}

// ------------------------------------------------------------------ binary

fn bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_daily-job-alert"))
}

#[test]
fn the_binary_resolves_against_a_loopback_alertmanager() {
    let fake = ok_fake();
    let out = bin()
        .args(args(
            &fake.addr().to_string(),
            "resolve",
            "md-lake-seal@bybit.service",
        ))
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let a = alert(&fake.requests());
    assert_eq!(a["labels"]["unit"], "md-lake-seal@bybit.service");
    assert_eq!(a["labels"]["venue"], "bybit");
    // endsAt ≤ now on the wall clock (RFC 3339 UTC with milliseconds sorts
    // as text).
    let ends = a["endsAt"].as_str().unwrap().to_string();
    let after = daily_job_alert::rfc3339_ms(SystemTime::now()).unwrap();
    assert!(ends <= after, "{ends} > {after}");
}

#[test]
fn the_binary_refuses_a_bad_unit_or_address_with_exit_2_and_posts_nothing() {
    let fake = ok_fake();
    let am = fake.addr().to_string();
    for a in [
        args(&am, "fire", "md-collector@bybit.service"),
        args(&am, "fire", "md-archiver@by\"bit.service"),
        args(&am, "resolve", "oms-node.service"),
        args("192.0.2.1:9093", "fire", "oms-export.service"),
        args(&am, "notify", "oms-export.service"),
        vec![],
    ] {
        let out = bin().args(&a).output().unwrap();
        assert_eq!(out.status.code(), Some(2), "{a:?}");
        assert!(!out.stderr.is_empty(), "{a:?}");
    }
    assert!(fake.requests().is_empty());
}

#[test]
fn the_binary_gives_up_on_a_dead_alertmanager_with_exit_1() {
    let t = Instant::now();
    let out = bin()
        .args(args(
            &dead_addr().to_string(),
            "resolve",
            "oms-export.service",
        ))
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(!out.stderr.is_empty());
    // The default retries: bounded by Retry::DEFAULT.total.
    assert!(
        t.elapsed() <= Retry::DEFAULT.total + Duration::from_secs(5),
        "{:?}",
        t.elapsed()
    );
}
