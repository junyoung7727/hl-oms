//! The handler of a daily job's end (ADR-043). `daily-job-alert@.service`
//! (the jobs' `OnFailure=`) posts the alert `DailyJobFailed` (P2) to the
//! loopback Alertmanager; `daily-job-resolve@.service` (`OnSuccess=`) posts
//! the same labels with `endsAt` = now, which resolves it. The instance of
//! both is the job unit's full name (`%n`).
//!
//! Only the four daily jobs are accepted: `md-lake-seal@<venue>.service`,
//! `md-archiver@<venue>.service`, `crypto-lake-audit@<venue>.service` with a
//! venue of `[a-z0-9_-]+`, and `oms-export.service`. Anything else is
//! refused before the unit state is read or anything is posted.
//!
//! Time: `startsAt` and `endsAt` come from the wall clock given to [`run`]
//! (Alertmanager compares them with its own wall clock; a step back of the
//! clock moves them back by as much). The retry bound uses the steady clock.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value, json};

pub const ALERT_NAME: &str = "DailyJobFailed";
pub const SEVERITY: &str = "P2";
/// Alertmanager's API v2 path for new alerts.
pub const ALERTS_PATH: &str = "/api/v2/alerts";
/// How long a fired alert stays firing when nothing resolves it: longer
/// than one daily period, so a daily job that keeps failing stays firing
/// (판단(모델 아님)).
pub const FIRING_FOR: Duration = Duration::from_secs(26 * 3600);
/// The one job without a venue.
pub const EXPORT_UNIT: &str = "oms-export.service";

const USAGE: &str = "usage: daily-job-alert --alertmanager 127.0.0.1:<port> fire|resolve <unit>";

/// Why the handler did not post.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// The command line, the unit name or the address was refused; nothing
    /// was posted (exit 2).
    Refused(String),
    /// Alertmanager did not take the alert within the retries (exit 1).
    NotPosted(String),
}

/// Retries of the post. Each attempt connects, writes and reads within
/// `per_try` and within what is left of `total`; non-2xx answers and I/O
/// errors are retried after `pause`, up to `attempts` in all.
#[derive(Debug, Clone, Copy)]
pub struct Retry {
    pub attempts: u32,
    pub pause: Duration,
    pub per_try: Duration,
    pub total: Duration,
}

impl Retry {
    /// Four attempts, 2 s apart, 5 s each, 30 s in all (판단(모델 아님)).
    pub const DEFAULT: Retry = Retry {
        attempts: 4,
        pause: Duration::from_secs(2),
        per_try: Duration::from_secs(5),
        total: Duration::from_secs(30),
    };
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Fire,
    Resolve,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Seal,
    Archiver,
    Audit,
    Export,
}

const VENUE_TEMPLATES: &[(&str, Kind)] = &[
    ("md-lake-seal", Kind::Seal),
    ("md-archiver", Kind::Archiver),
    ("crypto-lake-audit", Kind::Audit),
];

struct Job<'a> {
    unit: &'a str,
    kind: Kind,
    venue: Option<&'a str>,
}

/// The job of a unit name, or why it is refused.
fn job(unit: &str) -> Result<Job<'_>, String> {
    if unit == EXPORT_UNIT {
        return Ok(Job {
            unit,
            kind: Kind::Export,
            venue: None,
        });
    }
    let refused = || format!("unit {unit:?} is not one of the four daily jobs");
    let (template, venue) = unit
        .strip_suffix(".service")
        .and_then(|r| r.split_once('@'))
        .ok_or_else(refused)?;
    let kind = VENUE_TEMPLATES
        .iter()
        .find(|(t, _)| *t == template)
        .map(|(_, k)| *k)
        .ok_or_else(refused)?;
    let venue_ok = !venue.is_empty()
        && venue
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-');
    if !venue_ok {
        return Err(format!("unit {unit:?}: the venue must be [a-z0-9_-]+"));
    }
    Ok(Job {
        unit,
        kind,
        venue: Some(venue),
    })
}

/// The Alertmanager address: a loopback address and port only.
fn alertmanager(v: &str) -> Result<SocketAddr, String> {
    let addr: SocketAddr = v
        .parse()
        .map_err(|_| format!("--alertmanager {v:?} is not an address and port; {USAGE}"))?;
    if !addr.ip().is_loopback() {
        return Err(format!("--alertmanager {addr} is not a loopback address"));
    }
    Ok(addr)
}

/// `Result` and `ExecMainStatus` of `systemctl show -p Result -p
/// ExecMainStatus <unit>`; `None` unless both are there and plain (a
/// lower-case word, a number).
fn outcome(show: &str) -> Option<(String, u32)> {
    let mut result = None;
    let mut status = None;
    for line in show.lines() {
        match line.split_once('=') {
            Some(("Result", v))
                if !v.is_empty() && v.bytes().all(|b| b.is_ascii_lowercase() || b == b'-') =>
            {
                result = Some(v.to_string());
            }
            Some(("ExecMainStatus", v)) => status = v.parse().ok(),
            _ => {}
        }
    }
    Some((result?, status?))
}

/// The annotation `summary`: which job, how it ended, the next step.
fn summary(job: &Job, mode: Mode, outcome: Option<&(String, u32)>) -> String {
    let what = match job.kind {
        Kind::Seal => "레이크 봉인",
        Kind::Archiver => "아카이버(L1 만들기)",
        Kind::Audit => "레이크 감사(verify와 qdp 감사기)",
        Kind::Export => "저널 내보내기",
    };
    let unit = job.unit;
    if mode == Mode::Resolve {
        return format!("{what} 다시 성공: {unit}");
    }
    // `ExecMainStatus` is an exit code only after `exit-code`; after a kill
    // or a timeout it may be the signal. A failed dependency (a mount, a
    // `Requires=`) starts the handler without a run, so the unit still
    // holds the last run's `success`.
    let how = match outcome {
        Some((result, _)) if result == "success" => format!(
            "작업이 돌지 못함(의존 단위·마운트 실패 등, Result는 앞 실행의 success), systemctl status {unit}로 본다"
        ),
        Some((result, status)) if result == "exit-code" => {
            format!("Result={result}, 종료 코드 {status}")
        }
        Some((result, status)) => format!("Result={result}, ExecMainStatus={status}"),
        None => "Result와 종료 코드를 읽지 못함(systemctl show 실패)".to_string(),
    };
    let more = match job.kind {
        Kind::Seal => "",
        Kind::Archiver => {
            " 메모리 상한(Result=oom-kill)이면 docs/operations/observability.md §4의 손 실행(더 높은 MemoryMax)으로 한 번 돌린다."
        }
        Kind::Audit => " 종료 코드의 뜻은 docs/operations/observability.md §4.1.",
        Kind::Export => " 종료 코드의 뜻은 docs/operations/observability.md §13.7.",
    };
    format!("{what} 실패: {unit}, {how}. 다음: journalctl -u {unit}로 원인을 본다.{more}")
}

/// RFC 3339 UTC with milliseconds, e.g. `2026-12-03T01:10:05.250Z`
/// (rounded down); `None` before 1970.
pub fn rfc3339_ms(t: SystemTime) -> Option<String> {
    let ms = i64::try_from(t.duration_since(UNIX_EPOCH).ok()?.as_millis()).ok()?;
    let secs = ms / 1000;
    let days = secs / 86_400;
    let sec = secs % 86_400;
    // Civil date from days since 1970-01-01 (H. Hinnant's algorithm, as in
    // obs-push's rfc3339_ns).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    Some(format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{:03}Z",
        sec / 3600,
        sec / 60 % 60,
        sec % 60,
        ms % 1000
    ))
}

/// The request body: a list of one alert, built as JSON values (no text of
/// the unit is spliced into JSON).
fn body(
    job: &Job,
    mode: Mode,
    now: SystemTime,
    outcome: Option<&(String, u32)>,
) -> Result<String, String> {
    let ends = match mode {
        Mode::Fire => now.checked_add(FIRING_FOR),
        Mode::Resolve => Some(now),
    };
    let (Some(starts), Some(ends)) = (rfc3339_ms(now), ends.and_then(rfc3339_ms)) else {
        return Err("the wall clock is before 1970 or out of range".into());
    };
    let mut labels = Map::new();
    labels.insert("alertname".into(), ALERT_NAME.into());
    labels.insert("severity".into(), SEVERITY.into());
    labels.insert("unit".into(), job.unit.into());
    if let Some(v) = job.venue {
        labels.insert("venue".into(), v.into());
    }
    let alert = json!([{
        "labels": Value::Object(labels),
        "annotations": {"summary": summary(job, mode, outcome)},
        "startsAt": starts,
        "endsAt": ends,
    }]);
    Ok(alert.to_string())
}

/// One POST; the HTTP status of the answer.
fn post_once(addr: SocketAddr, body: &str, limit: Duration) -> Result<u16, String> {
    let end = Instant::now() + limit;
    let left = || {
        end.checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or_else(|| "timed out".to_string())
    };
    let mut s = TcpStream::connect_timeout(&addr, left()?).map_err(|e| format!("connect: {e}"))?;
    let request = format!(
        "POST {ALERTS_PATH} HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    s.set_write_timeout(Some(left()?))
        .and_then(|()| s.write_all(request.as_bytes()))
        .map_err(|e| format!("write: {e}"))?;
    // The status line only, within 1 KiB.
    let mut got = Vec::new();
    let mut buf = [0u8; 256];
    let line_end = loop {
        if let Some(i) = got.windows(2).position(|w| w == b"\r\n") {
            break i;
        }
        if got.len() > 1024 {
            return Err("no status line in the first 1 KiB".into());
        }
        s.set_read_timeout(Some(left()?))
            .map_err(|e| format!("read: {e}"))?;
        let n = s.read(&mut buf).map_err(|e| format!("read: {e}"))?;
        if n == 0 {
            return Err("closed before an answer".into());
        }
        got.extend_from_slice(&buf[..n]);
    };
    let line = String::from_utf8_lossy(&got[..line_end]);
    let mut words = line.split_whitespace();
    match (
        words.next(),
        words.next().and_then(|c| c.parse::<u16>().ok()),
    ) {
        (Some(v), Some(code)) if v.starts_with("HTTP/1.") => Ok(code),
        _ => Err("not an HTTP status line".into()),
    }
}

/// Posts `body` until Alertmanager answers 2xx, within `retry`.
fn post(addr: SocketAddr, body: &str, retry: &Retry) -> Result<(), String> {
    let start = Instant::now();
    let left = || retry.total.saturating_sub(start.elapsed());
    let mut last = "no attempt within the total time".to_string();
    for attempt in 1..=retry.attempts {
        // After `total` each attempt times out at once.
        match post_once(addr, body, retry.per_try.min(left())) {
            Ok(code) if (200..300).contains(&code) => return Ok(()),
            Ok(code) => last = format!("attempt {attempt}: HTTP {code}"),
            Err(e) => last = format!("attempt {attempt}: {e}"),
        }
        if attempt < retry.attempts {
            std::thread::sleep(retry.pause.min(left()));
        }
    }
    Err(format!(
        "Alertmanager at {addr} did not take the alert: {last}"
    ))
}

/// `--alertmanager <addr> fire|resolve <unit>`. `show` gives the output of
/// `systemctl show -p Result -p ExecMainStatus <unit>` (fire only; `None`
/// when it failed: the alert is posted without them). `now` is the wall
/// clock.
pub fn run(
    args: &[String],
    show: impl FnOnce(&str) -> Option<String>,
    now: SystemTime,
    retry: &Retry,
) -> Result<(), Failure> {
    let [flag, addr, mode, unit] = args else {
        return Err(Failure::Refused(USAGE.into()));
    };
    if flag != "--alertmanager" {
        return Err(Failure::Refused(USAGE.into()));
    }
    let addr = alertmanager(addr).map_err(Failure::Refused)?;
    let mode = match mode.as_str() {
        "fire" => Mode::Fire,
        "resolve" => Mode::Resolve,
        _ => return Err(Failure::Refused(USAGE.into())),
    };
    let job = job(unit).map_err(Failure::Refused)?;
    let state = match mode {
        Mode::Fire => show(job.unit).as_deref().and_then(outcome),
        Mode::Resolve => None,
    };
    let body = body(&job, mode, now, state.as_ref()).map_err(Failure::NotPosted)?;
    post(addr, &body, retry).map_err(Failure::NotPosted)
}
