//! daily-job-alert (ADR-043, ADR-045). Alertmanager and VictoriaMetrics are
//! loopback `http-fake`s; the unit state that `systemctl show` would print
//! is given to `run`. No test opens a non-loopback socket. The binary tests
//! run the binary, which reads `/usr/bin/systemctl show` for the unit (read
//! only; its output is not checked).

#![allow(clippy::unwrap_used)]

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::process::Command;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use daily_job_alert::{ALERTS_PATH, Failure, METRICS_PATH, Retry, run};
use http_fake::{Answer, FakeHttp, Request, dead_addr};
use serde_json::{Value, json};

/// 2026-12-03T01:10:05.250Z on the wall clock.
fn now() -> SystemTime {
    UNIX_EPOCH + Duration::from_millis(1_796_260_205_250)
}
const NOW: &str = "2026-12-03T01:10:05.250Z";
/// `NOW` + 26 h.
const NOW_PLUS_26H: &str = "2026-12-04T03:10:05.250Z";
/// `NOW` + 74 h.
const NOW_PLUS_74H: &str = "2026-12-06T03:10:05.250Z";

const FAILED: &str = "Result=exit-code\nExecMainStatus=3\n";

fn quick() -> Retry {
    Retry {
        attempts: 3,
        pause: Duration::from_millis(10),
        per_try: Duration::from_secs(2),
        total: Duration::from_secs(10),
    }
}

fn args(am: &str, vm: &str, mode: &str, unit: &str) -> Vec<String> {
    ["--alertmanager", am, "--vm", vm, mode, unit]
        .iter()
        .map(ToString::to_string)
        .collect()
}

/// Runs the handler against `fake` (Alertmanager) and a VictoriaMetrics
/// that takes everything; returns its result and the units that
/// `systemctl show` was asked about.
fn handle(
    fake: &FakeHttp,
    mode: &str,
    unit: &str,
    show: Option<&str>,
) -> (Result<(), Failure>, Vec<String>) {
    handle_both(fake, &ok_fake(), mode, unit, show)
}

/// Runs the handler against `am` and `vm`.
fn handle_both(
    am: &FakeHttp,
    vm: &FakeHttp,
    mode: &str,
    unit: &str,
    show: Option<&str>,
) -> (Result<(), Failure>, Vec<String>) {
    let asked = RefCell::new(Vec::new());
    let r = run(
        &args(&am.addr().to_string(), &vm.addr().to_string(), mode, unit),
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

/// All annotations, a line each: what the message shows.
fn summary(a: &Value) -> String {
    let text = |k: &str| a["annotations"][k].as_str().map(str::to_string);
    [text("summary"), text("action"), text("detail")].into_iter().flatten().collect::<Vec<_>>().join("\n")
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
        // The archiver's next step: the runbook's manual run with a higher cap.
        "quant-data-platform docs/runbook.md",
        "손 실행",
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
fn a_failed_macro_or_kr_run_fires_past_the_days_it_does_not_run() {
    // Tuesday to Saturday and Monday to Friday: the alert of the last day
    // must last until the next run.
    for (job, name) in [("macro", "거시지표 수집"), ("kr", "한국 데이터 수집")] {
        let unit = format!("{job}.service");
        let (am, vm) = (ok_fake(), ok_fake());
        let show = Some("Result=exit-code\nExecMainStatus=4\n");
        let (r, _) = handle_both(&am, &vm, "fire", &unit, show);
        assert_eq!(r, Ok(()));
        let a = alert(&am.requests());
        assert_eq!(
            a["labels"],
            json!({
                "alertname": "DailyJobFailed",
                "severity": "P2",
                "unit": unit,
            })
        );
        assert_eq!(a["endsAt"], NOW_PLUS_74H);
        let s = summary(&a);
        assert!(s.contains(&format!("{name} 실패")), "{s}");
        assert!(s.contains("종료 코드 4"), "{s}");
        assert!(s.contains(&format!("journalctl -u {unit}")), "{s}");
        let pushed = String::from_utf8(vm.requests()[0].body.clone()).unwrap();
        assert!(
            pushed.contains(&format!("daily_job_last_ok{{job=\"{job}\"}} 0 ")),
            "{pushed}"
        );

        let fake = ok_fake();
        let (r, _) = handle(&fake, "resolve", &unit, None);
        assert_eq!(r, Ok(()));
        assert_eq!(alert(&fake.requests())["endsAt"], NOW);
    }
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
    // The resolve reads the unit state too (for the job metrics, ADR-045).
    assert_eq!(asked, ["crypto-lake-audit@bybit.service"]);
    let a = alert(&fake.requests());
    assert_eq!(a["labels"], fired["labels"]);
    // endsAt ≤ now: Alertmanager reads the alert as resolved.
    assert_eq!(a["endsAt"], NOW);
    assert_eq!(a["startsAt"], NOW);
    assert_eq!(summary(&a), "레이크 감사(verify와 qdp 감사기) 다시 성공");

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
        "macro",
        "macro.timer",
        "macro@bybit.service",
        "kr",
        "kr@bybit.service",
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
            let (am, vm) = (ok_fake(), ok_fake());
            let (r, asked) = handle_both(&am, &vm, mode, unit, Some(FAILED));
            assert!(
                matches!(r, Err(Failure::Refused(_))),
                "{unit:?} {mode}: {r:?}"
            );
            assert!(asked.is_empty(), "{unit:?}");
            std::thread::sleep(Duration::from_millis(20));
            // Neither the alert nor the metrics.
            assert!(am.requests().is_empty(), "{unit:?} {mode}");
            assert!(vm.requests().is_empty(), "{unit:?} {mode}");
        }
    }
}

/// The command line with `[flag, value]` pairs and the rest as given.
fn line(parts: &[&str]) -> Vec<String> {
    parts.iter().map(ToString::to_string).collect()
}

#[test]
fn only_a_loopback_alertmanager_and_known_modes_are_accepted() {
    // And a loopback VictoriaMetrics (ADR-045).
    let (am, vm) = (ok_fake(), ok_fake());
    let unit = "md-archiver@bybit.service";
    let port = am.addr().port();
    let a = am.addr().to_string();
    let v = vm.addr().to_string();
    let vport = vm.addr().port();
    let not_loopback = |p: u16| {
        [
            format!("10.0.0.1:{p}"),
            format!("0.0.0.0:{p}"),
            format!("localhost:{p}"),
            format!("http://127.0.0.1:{p}"),
            "127.0.0.1".to_string(),
        ]
    };
    let mut refused = Vec::new();
    for bad in not_loopback(port) {
        refused.push(args(&bad, &v, "fire", unit));
    }
    for bad in not_loopback(vport) {
        refused.push(args(&a, &bad, "fire", unit));
    }
    refused.extend([
        args(&a, &v, "fail", unit),
        args(&a, &v, "", unit),
        // Without --vm (the command line of ADR-043): --vm is required.
        line(&["--alertmanager", &a, "fire", unit]),
        line(&["--alertmanager", &a, "--vm", &v, "fire"]),
        line(&["--alertmanager", &a, "--vm", &v, "fire", unit, unit]),
        line(&["--am", &a, "--vm", &v, "fire", unit]),
        line(&["--alertmanager", &a, "--victoriametrics", &v, "fire", unit]),
        // The flags in the other order.
        line(&["--vm", &v, "--alertmanager", &a, "fire", unit]),
        vec![],
    ]);
    for args in refused {
        let r = run(&args, |_: &str| Some(FAILED.to_string()), now(), &quick());
        assert!(matches!(r, Err(Failure::Refused(_))), "{args:?}: {r:?}");
    }
    std::thread::sleep(Duration::from_millis(20));
    assert!(am.requests().is_empty());
    assert!(vm.requests().is_empty());
    // Other spellings of loopback pass.
    for addr in [format!("127.0.0.1:{port}"), format!("[::1]:{port}")] {
        if addr.starts_with('[') && std::net::TcpListener::bind("[::1]:0").is_err() {
            continue;
        }
        let r = run(
            &args(&addr, &v, "resolve", unit),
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
    let vm = ok_fake();
    let v = vm.addr().to_string();
    // Refused: nothing listens.
    let dead = dead_addr().to_string();
    let t = Instant::now();
    let r = run(
        &args(&dead, &v, "resolve", "oms-export.service"),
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
        &args(
            &fake.addr().to_string(),
            &v,
            "resolve",
            "oms-export.service",
        ),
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
fn a_down_or_hung_vm_ends_within_the_total_bound() {
    let slow = Retry {
        attempts: 3,
        pause: Duration::from_millis(20),
        per_try: Duration::from_secs(5),
        total: Duration::from_millis(400),
    };
    let am = ok_fake();
    let a = am.addr().to_string();
    let hung = FakeHttp::start(Answer::Hang);
    for vm in [dead_addr().to_string(), hung.addr().to_string()] {
        let t = Instant::now();
        let r = run(
            &args(&a, &vm, "resolve", "oms-export.service"),
            |_: &str| None,
            now(),
            &slow,
        );
        assert!(matches!(r, Err(Failure::NotPushed(_))), "{vm}: {r:?}");
        assert!(
            t.elapsed() < Duration::from_millis(1500),
            "{vm}: {:?}",
            t.elapsed()
        );
    }
    assert_eq!(am.requests().len(), 2);
}

#[test]
fn the_default_retry_fits_the_handler_units_start_timeout() {
    let d = Retry::DEFAULT;
    assert!(d.attempts >= 2);
    assert!(d.per_try <= d.total);
    // daily-job-alert@.service: TimeoutStartSec=90 covers systemctl show
    // (D-Bus's 25 s), the alert's posts and the metrics' posts.
    assert!(d.total * 2 + Duration::from_secs(25) < Duration::from_secs(90));
}

// ------------------------------------------------------------ job metrics

/// `now()` in milliseconds and whole seconds.
const NOW_MS: &str = "1796260205250";
const NOW_S: &str = "1796260205";

/// An archiver killed at its cap: 754.5 s, 4 GiB peak of a 4 GiB cap,
/// 812.345678901 s of CPU.
const ARCHIVER_OOM: &str = "Result=oom-kill\nExecMainStatus=9\nExecMainStartTimestampMonotonic=1000000000\nExecMainExitTimestampMonotonic=1754500000\nMemoryPeak=4294967296\nMemoryMax=4294967296\nCPUUsageNSec=812345678901\n";

/// The lines of the one metrics push.
fn pushed(reqs: &[Request]) -> BTreeSet<String> {
    assert_eq!(reqs.len(), 1, "{reqs:?}");
    let r = &reqs[0];
    assert_eq!(r.method, "POST");
    assert_eq!(r.target, METRICS_PATH);
    assert_eq!(r.header("content-type"), Some("text/plain"));
    r.body_str().lines().map(str::to_string).collect()
}

/// `name{labels} value <now in ms>` for each `(name, value)`.
fn want(labels: &str, rows: &[(&str, &str)]) -> BTreeSet<String> {
    rows.iter()
        .map(|(name, value)| format!("{name}{{{labels}}} {value} {NOW_MS}"))
        .collect()
}

#[test]
fn a_failed_job_pushes_its_result_duration_memory_and_cpu() {
    let (am, vm) = (ok_fake(), ok_fake());
    let (r, asked) = handle_both(
        &am,
        &vm,
        "fire",
        "md-archiver@bybit.service",
        Some(ARCHIVER_OOM),
    );
    assert_eq!(r, Ok(()));
    assert_eq!(asked, ["md-archiver@bybit.service"]);
    // The alert as before, from the same unit state.
    let s = summary(&alert(&am.requests()));
    assert!(s.contains("Result=oom-kill, ExecMainStatus=9"), "{s}");
    assert_eq!(
        pushed(&vm.requests()),
        want(
            "job=\"md-archiver\",venue=\"bybit\"",
            &[
                ("daily_job_last_end_ts", NOW_S),
                ("daily_job_last_ok", "0"),
                ("daily_job_duration_seconds", "754.5"),
                ("daily_job_memory_peak_bytes", "4294967296"),
                ("daily_job_memory_max_bytes", "4294967296"),
                ("daily_job_cpu_seconds", "812.345678901"),
            ]
        )
    );
}

#[test]
fn a_succeeded_job_pushes_ok_and_its_success_time() {
    let show = "Result=success\nExecMainStatus=0\nExecMainStartTimestampMonotonic=5000000\nExecMainExitTimestampMonotonic=5250000\nMemoryPeak=12582912\nMemoryMax=1073741824\nCPUUsageNSec=125000000\n";
    for (unit, labels) in [
        (
            "md-lake-seal@bybit.service",
            "job=\"md-lake-seal\",venue=\"bybit\"",
        ),
        (
            "crypto-lake-audit@hyper_liquid-2.service",
            "job=\"crypto-lake-audit\",venue=\"hyper_liquid-2\"",
        ),
        // The export has no venue label.
        ("oms-export.service", "job=\"oms-export\""),
    ] {
        let (am, vm) = (ok_fake(), ok_fake());
        let (r, asked) = handle_both(&am, &vm, "resolve", unit, Some(show));
        assert_eq!(r, Ok(()), "{unit}");
        assert_eq!(asked, [unit]);
        assert_eq!(alert(&am.requests())["endsAt"], NOW);
        assert_eq!(
            pushed(&vm.requests()),
            want(
                labels,
                &[
                    ("daily_job_last_end_ts", NOW_S),
                    ("daily_job_last_ok", "1"),
                    ("daily_job_last_success_ts", NOW_S),
                    ("daily_job_duration_seconds", "0.25"),
                    ("daily_job_memory_peak_bytes", "12582912"),
                    ("daily_job_memory_max_bytes", "1073741824"),
                    ("daily_job_cpu_seconds", "0.125"),
                ]
            ),
            "{unit}"
        );
    }
}

#[test]
fn values_systemd_does_not_set_are_left_out() {
    for show in [
        // As systemctl prints them: no accounting, no cap, never started.
        Some(
            "Result=success\nExecMainStatus=0\nExecMainStartTimestampMonotonic=0\nExecMainExitTimestampMonotonic=0\nMemoryPeak=[not set]\nMemoryMax=infinity\nCPUUsageNSec=[not set]\n",
        ),
        // Empty values, values that do not parse.
        Some(
            "ExecMainStartTimestampMonotonic=\nExecMainExitTimestampMonotonic=7\nMemoryPeak=\nMemoryMax=4G\nCPUUsageNSec=-1\n",
        ),
        Some(
            "ExecMainStartTimestampMonotonic=5\nExecMainExitTimestampMonotonic=\nMemoryPeak=12x\nMemoryMax= 4\nCPUUsageNSec=1.5\n",
        ),
        // An exit before the start: the job is running again.
        Some("ExecMainStartTimestampMonotonic=9000000\nExecMainExitTimestampMonotonic=5000000\n"),
        // Missing, or systemctl failed.
        Some(""),
        None,
    ] {
        let (am, vm) = (ok_fake(), ok_fake());
        let (r, _) = handle_both(&am, &vm, "fire", "md-archiver@bybit.service", show);
        assert_eq!(r, Ok(()), "{show:?}");
        assert_eq!(
            pushed(&vm.requests()),
            want(
                "job=\"md-archiver\",venue=\"bybit\"",
                &[("daily_job_last_end_ts", NOW_S), ("daily_job_last_ok", "0")]
            ),
            "{show:?}"
        );
        let (am, vm) = (ok_fake(), ok_fake());
        let (r, _) = handle_both(&am, &vm, "resolve", "oms-export.service", show);
        assert_eq!(r, Ok(()), "{show:?}");
        assert_eq!(
            pushed(&vm.requests()),
            want(
                "job=\"oms-export\"",
                &[
                    ("daily_job_last_end_ts", NOW_S),
                    ("daily_job_last_ok", "1"),
                    ("daily_job_last_success_ts", NOW_S),
                ]
            ),
            "{show:?}"
        );
    }
}

#[test]
fn a_vm_that_refuses_fails_the_handler_after_the_alert_was_posted() {
    for status in [500, 400, 503] {
        let am = ok_fake();
        let vm = FakeHttp::start(Answer::Reply(status, String::new()));
        let (r, _) = handle_both(
            &am,
            &vm,
            "fire",
            "md-archiver@bybit.service",
            Some(ARCHIVER_OOM),
        );
        let Err(Failure::NotPushed(why)) = r else {
            panic!("{status}: {r:?}");
        };
        assert!(why.contains(&format!("HTTP {status}")), "{why}");
        // The alert went first and once; the push was retried.
        assert_eq!(
            alert(&am.requests())["labels"]["alertname"],
            "DailyJobFailed"
        );
        assert_eq!(vm.requests().len(), 3, "{status}");
    }
    // A later 2xx ends the retries.
    let am = ok_fake();
    let vm = FakeHttp::start(Answer::Reply(204, String::new()));
    vm.script([Answer::Reply(500, String::new())]);
    let (r, _) = handle_both(&am, &vm, "resolve", "oms-export.service", None);
    assert_eq!(r, Ok(()));
    assert_eq!(vm.requests().len(), 2);
}

#[test]
fn a_failed_alert_still_pushes_the_metrics_and_fails() {
    // The dashboard shows the failed job while Alertmanager is down.
    let am = FakeHttp::start(Answer::Reply(500, String::new()));
    let vm = ok_fake();
    let (r, _) = handle_both(
        &am,
        &vm,
        "fire",
        "md-archiver@bybit.service",
        Some(ARCHIVER_OOM),
    );
    assert!(matches!(r, Err(Failure::NotPosted(_))), "{r:?}");
    assert_eq!(am.requests().len(), 3);
    assert!(pushed(&vm.requests()).contains(&format!(
        "daily_job_last_ok{{job=\"md-archiver\",venue=\"bybit\"}} 0 {NOW_MS}"
    )));
    // Both down: one failure that names both.
    let am = FakeHttp::start(Answer::Reply(500, String::new()));
    let vm = FakeHttp::start(Answer::Reply(500, String::new()));
    let (r, _) = handle_both(
        &am,
        &vm,
        "fire",
        "md-archiver@bybit.service",
        Some(ARCHIVER_OOM),
    );
    let Err(Failure::NotPosted(why)) = r else {
        panic!("{r:?}");
    };
    assert!(
        why.contains("Alertmanager") && why.contains("VictoriaMetrics"),
        "{why}"
    );
}

// ------------------------------------------------------------------ binary

fn bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_daily-job-alert"))
}

#[test]
fn the_binary_resolves_against_a_loopback_alertmanager() {
    let (am, vm) = (ok_fake(), ok_fake());
    let out = bin()
        .args(args(
            &am.addr().to_string(),
            &vm.addr().to_string(),
            "resolve",
            "md-lake-seal@bybit.service",
        ))
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let a = alert(&am.requests());
    assert_eq!(a["labels"]["unit"], "md-lake-seal@bybit.service");
    assert_eq!(a["labels"]["venue"], "bybit");
    // endsAt ≤ now on the wall clock (RFC 3339 UTC with milliseconds sorts
    // as text).
    let ends = a["endsAt"].as_str().unwrap().to_string();
    let after = daily_job_alert::rfc3339_ms(SystemTime::now()).unwrap();
    assert!(ends <= after, "{ends} > {after}");
    // The metrics went too (what systemctl printed is not checked).
    let lines = pushed(&vm.requests());
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("daily_job_last_ok{job=\"md-lake-seal\",venue=\"bybit\"} 1 ")),
        "{lines:?}"
    );
}

#[test]
fn the_binary_refuses_a_bad_unit_or_address_with_exit_2_and_posts_nothing() {
    let (am, vm) = (ok_fake(), ok_fake());
    let a = am.addr().to_string();
    let v = vm.addr().to_string();
    for args in [
        args(&a, &v, "fire", "md-collector@bybit.service"),
        args(&a, &v, "fire", "md-archiver@by\"bit.service"),
        args(&a, &v, "resolve", "oms-node.service"),
        args("192.0.2.1:9093", &v, "fire", "oms-export.service"),
        args(&a, "192.0.2.1:8428", "fire", "oms-export.service"),
        args(&a, &v, "notify", "oms-export.service"),
        line(&["--alertmanager", &a, "resolve", "oms-export.service"]),
        vec![],
    ] {
        let out = bin().args(&args).output().unwrap();
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert!(!out.stderr.is_empty(), "{args:?}");
    }
    assert!(am.requests().is_empty());
    assert!(vm.requests().is_empty());
}

#[test]
fn the_binary_gives_up_on_a_dead_alertmanager_with_exit_1() {
    let vm = ok_fake();
    let t = Instant::now();
    let out = bin()
        .args(args(
            &dead_addr().to_string(),
            &vm.addr().to_string(),
            "resolve",
            "oms-export.service",
        ))
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(!out.stderr.is_empty());
    // The default retries: bounded by Retry::DEFAULT.total for the alert,
    // then the metrics.
    assert!(
        t.elapsed() <= Retry::DEFAULT.total * 2 + Duration::from_secs(5),
        "{:?}",
        t.elapsed()
    );
}

#[test]
fn the_binary_exits_1_when_vm_refuses_after_the_alert_was_posted() {
    let am = ok_fake();
    let vm = FakeHttp::start(Answer::Reply(500, String::new()));
    let t = Instant::now();
    let out = bin()
        .args(args(
            &am.addr().to_string(),
            &vm.addr().to_string(),
            "fire",
            "oms-export.service",
        ))
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("VictoriaMetrics"), "{err}");
    assert_eq!(
        alert(&am.requests())["labels"]["unit"],
        "oms-export.service"
    );
    assert_eq!(vm.requests().len() as u32, Retry::DEFAULT.attempts);
    assert!(
        t.elapsed() <= Retry::DEFAULT.total * 2 + Duration::from_secs(5),
        "{:?}",
        t.elapsed()
    );
}
