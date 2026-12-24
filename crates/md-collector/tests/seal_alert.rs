//! Ticket 06: `md-lake seal` sends one `[MD P1]` per run for the hours with
//! no open file (U6 spec D9, R4, R12), with no observability stack.

mod common;

use std::os::unix::fs::PermissionsExt;
use std::time::Duration;

use common::*;
use http_fake::{Answer, FakeHttp, dead_addr};
use md_lake::paths::L0Path;

/// 2026-01-02 14:00:00 UTC.
const T14: i64 = 1_767_362_400_000_000_000;
const TOKEN: &str = "123456:ABCdef_ghi-JKL";

fn token_file(dir: &std::path::Path, mode: u32) -> String {
    let p = dir.join("telegram.json");
    std::fs::write(&p, format!(r#"{{"token":"{TOKEN}","chat_id":"42"}}"#)).expect("write");
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(mode)).expect("chmod");
    p.to_string_lossy().into_owned()
}

fn run(dir: &std::path::Path, extra: &[&str], now_ns: i64) -> (i32, String, String) {
    let mut args = vec![
        "seal".to_string(),
        "--venue".into(),
        "bybit".into(),
        "--lake".into(),
        dir.join("lake").to_string_lossy().into_owned(),
        "--first-hour".into(),
        "2026-01-02T14".into(),
        "--now-ns".into(),
        now_ns.to_string(),
    ];
    args.extend(extra.iter().map(|s| s.to_string()));
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_md-lake"))
        .args(&args)
        .env("MD_LAKE_TEST_ALLOW_FUTURE_NOW", "1")
        .output()
        .expect("run md-lake");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn texts(f: &FakeHttp) -> Vec<String> {
    f.requests()
        .iter()
        .filter_map(|r| serde_json::from_slice::<serde_json::Value>(&r.body).ok())
        .map(|v| v["text"].as_str().unwrap_or_default().to_string())
        .collect()
}

#[test]
fn seal_sends_one_md_p1_for_down_hours() {
    let dir = test_dir("seal-alert");
    let tg = FakeHttp::start(Answer::Reply(200, r#"{"ok":true}"#.into()));
    let file = token_file(&dir, 0o600);
    // Hours 14 and 15 are closed and have no open file. No VictoriaMetrics
    // is involved: without --vm the seal pushes nothing.
    let now = T14 + 2 * HOUR + S;
    let (code, out, err) = run(
        &dir,
        &["--telegram", &file, "--telegram-api", &tg.url()],
        now,
    );
    assert_eq!(code, 0, "{out}\n{err}");
    let t = texts(&tg);
    assert_eq!(t.len(), 1, "one message per run: {t:?}");
    assert!(t[0].starts_with("[MD P1] bybit "), "{}", t[0]);
    assert!(t[0].contains("2026-01-02T14, 2026-01-02T15"), "{}", t[0]);
    assert!(t[0].contains("2개"), "{}", t[0]);
    assert!(!err.contains(TOKEN) && !out.contains(TOKEN));
    // The next run finds both hours settled: no message.
    let (code, _, _) = run(
        &dir,
        &["--telegram", &file, "--telegram-api", &tg.url()],
        now,
    );
    assert_eq!(code, 0);
    assert_eq!(texts(&tg).len(), 1);
}

#[test]
fn seal_alert_failure_keeps_exit_code() {
    let dir = test_dir("seal-alert-dead");
    let file = token_file(&dir, 0o600);
    let dead = format!("http://{}", dead_addr());
    let t0 = std::time::Instant::now();
    let (code, out, err) = run(
        &dir,
        &["--telegram", &file, "--telegram-api", &dead],
        T14 + HOUR + S,
    );
    assert_eq!(code, 0, "{out}\n{err}");
    assert!(err.contains("not delivered"), "{err}");
    assert!(!err.contains(TOKEN), "{err}");
    assert!(t0.elapsed() < Duration::from_secs(30));
}

#[test]
fn seal_alert_config_refused_before_the_lake() {
    let dir = test_dir("seal-alert-refused");
    let tg = FakeHttp::start(Answer::Reply(200, r#"{"ok":true}"#.into()));
    let file = token_file(&dir, 0o644);
    let now = T14 + HOUR + S;
    let (code, _, err) = run(
        &dir,
        &["--telegram", &file, "--telegram-api", &tg.url()],
        now,
    );
    assert_eq!(code, 2, "{err}");
    assert!(err.contains("0600"), "{err}");
    let ok = token_file(&dir, 0o600);
    let (code, _, err) = run(
        &dir,
        &["--telegram", &ok, "--telegram-api", "http://example.com:80"],
        now,
    );
    assert_eq!(code, 2, "{err}");
    let (code, _, _) = run(&dir, &["--telegram-api", &tg.url()], now);
    assert_eq!(code, 2, "--telegram-api alone");
    assert!(!dir.join("lake").exists(), "nothing touched");
    assert!(tg.requests().is_empty());
}

/// The task states a run pushed: `(task, state)`.
fn pushed(vm: &FakeHttp) -> Vec<(String, String)> {
    vm.requests()
        .iter()
        .flat_map(|r| {
            assert_eq!(r.path(), "/api/v1/import/prometheus");
            let body = r.body_str();
            body.lines()
                .filter_map(|l| {
                    let rest = l.strip_prefix("lake_task_state{task=\"")?;
                    let (task, rest) = rest.split_once("\",venue=\"bybit\"} ")?;
                    Some((task.to_string(), rest.split(' ').next()?.to_string()))
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

#[test]
fn a_seal_records_its_tasks_and_a_dead_vm_does_not_fail_it() {
    let dir = test_dir("seal-tasks");
    let vm = FakeHttp::start(Answer::Reply(204, String::new()));
    let addr = vm.addr().to_string();
    let own = |t: &str, s: &str| (t.to_string(), s.to_string());
    // One closed hour, the day not over: the day seal had no work, so its
    // last result is left as it is.
    let (code, _, err) = run(&dir, &["--vm", &addr], T14 + HOUR + S);
    assert_eq!(code, 0, "{err}");
    assert_eq!(pushed(&vm), [own("hour_seal", "0")]);
    // The day is over.
    let vm = FakeHttp::start(Answer::Reply(204, String::new()));
    let (code, _, err) = run(&dir, &["--vm", &vm.addr().to_string()], T14 + 11 * HOUR + S);
    assert_eq!(code, 0, "{err}");
    assert_eq!(pushed(&vm), [own("hour_seal", "0"), own("day_seal", "0")]);
    // An hour that cannot be sealed: a folder where its seal log goes.
    let bad = test_dir("seal-tasks-bad");
    let log = L0Path::SealLog {
        venue: "bybit".into(),
        date: "2026-01-02".into(),
        hour: 14,
    };
    std::fs::create_dir_all(bad.join("lake").join(log.to_path())).expect("mkdir");
    let vm = FakeHttp::start(Answer::Reply(204, String::new()));
    let (code, _, _) = run(&bad, &["--vm", &vm.addr().to_string()], T14 + HOUR + S);
    assert_eq!(code, 1);
    assert_eq!(pushed(&vm), [own("hour_seal", "3")]);
    // The person's own day seal records it too, and a VictoriaMetrics that
    // is down changes no exit code.
    let days = |lake: &std::path::Path, vm: &str| {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_md-lake"))
            .args(["seal-days", "--venue", "bybit", "--first-hour", "2026-01-02T14"])
            .args(["--from", "2026-01-02", "--vm", vm, "--lake"])
            .arg(lake.join("lake"))
            .args(["--now-ns", &(T14 + 11 * HOUR + S).to_string()])
            .env("MD_LAKE_TEST_ALLOW_FUTURE_NOW", "1")
            .output()
            .expect("run md-lake");
        (out.status.code(), String::from_utf8_lossy(&out.stderr).into_owned())
    };
    let vm = FakeHttp::start(Answer::Reply(204, String::new()));
    assert_eq!(days(&dir, &vm.addr().to_string()).0, Some(0));
    // Sealed above already: no work, so no result.
    assert_eq!(pushed(&vm), []);
    let dead = dead_addr().to_string();
    let late = test_dir("seal-tasks-dead");
    let (code, _, err) = run(&late, &["--vm", &dead], T14 + 11 * HOUR + S);
    assert_eq!(code, 0, "{err}");
    assert!(err.contains("the task results"), "{err}");
    assert_eq!(days(&late, &dead).0, Some(0));
    // Off loopback: refused before the lake is touched.
    let far = test_dir("seal-tasks-far");
    assert_eq!(run(&far, &["--vm", "10.0.0.1:8428"], T14 + HOUR + S).0, 2);
    assert!(!far.join("lake").exists());
}

#[test]
fn the_task_command_records_the_audit_tasks_only() {
    let vm = FakeHttp::start(Answer::Reply(204, String::new()));
    let addr = vm.addr().to_string();
    let task = |name: &str, state: &str, to: &str| {
        let args = [
            "task", "--venue", "bybit", "--vm", to, "--task", name, "--result", state, "--seconds",
            "3", "--value", "1",
        ];
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_md-lake"))
            .args(args)
            .output()
            .expect("run md-lake");
        out.status.code()
    };
    for (name, state, to) in [
        ("hour_seal", "ok", addr.as_str()),
        ("nope", "ok", &addr),
        ("verify_raw", "good", &addr),
        ("verify_raw", "ok", "10.0.0.1:8428"),
    ] {
        assert_eq!(task(name, state, to), Some(2), "{name} {state} {to}");
    }
    assert!(vm.requests().is_empty());
    assert_eq!(task("verify_raw", "fail", &addr), Some(0));
    assert_eq!(pushed(&vm), [("verify_raw".to_string(), "3".to_string())]);
}
