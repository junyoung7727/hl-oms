//! The handler of a daily job's end (ADR-043, ADR-045).
//! `daily-job-alert@.service` (the jobs' `OnFailure=`) posts the alert
//! `DailyJobFailed` (P2) to the loopback Alertmanager;
//! `daily-job-resolve@.service` (`OnSuccess=`) posts the same labels with
//! `endsAt` = now, which resolves it. The instance of both is the job unit's
//! full name (`%n`). Then both push the job's gauges (result, duration,
//! memory peak and cap, CPU) to the loopback VictoriaMetrics for the crypto
//! dashboard.
//!
//! Only six jobs are accepted: `md-lake-seal@<venue>.service`,
//! `md-archiver@<venue>.service`, `crypto-lake-audit@<venue>.service` with a
//! venue of `[a-z0-9_-]+`, `oms-export.service`, `macro.service` and
//! `kr.service` (the unit files of the last two are in another repository).
//! Anything else is refused before the unit state is read or anything is
//! posted.
//!
//! Time: `startsAt`, `endsAt`, the gauges' timestamp and
//! `daily_job_last_end_ts` come from the wall clock given to [`run`]
//! (Alertmanager and VictoriaMetrics compare them with their own wall
//! clock; a step back of the clock moves them back by as much). The
//! duration is the difference of systemd's two monotonic timestamps of the
//! run. The retry bound uses the steady clock.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value, json};

pub const ALERT_NAME: &str = "DailyJobFailed";
pub const SEVERITY: &str = "P2";
/// Alertmanager's API v2 path for new alerts.
pub const ALERTS_PATH: &str = "/api/v2/alerts";
/// VictoriaMetrics' path for the Prometheus text format.
pub const METRICS_PATH: &str = "/api/v1/import/prometheus";
/// How long a fired alert stays firing when nothing resolves it: longer
/// than one daily period, so a daily job that keeps failing stays firing
/// (판단(모델 아님)).
pub const FIRING_FOR: Duration = Duration::from_secs(26 * 3600);
/// The same for `macro.service` and `kr.service`, which do not run on two
/// days of the week: longer than the last start before them to the end of
/// the next run (72 h and a limit of 30 or 60 min).
pub const FIVE_DAY_FIRING_FOR: Duration = Duration::from_secs(74 * 3600);
/// The jobs without a venue.
pub const EXPORT_UNIT: &str = "oms-export.service";
pub const MACRO_UNIT: &str = "macro.service";
pub const KR_UNIT: &str = "kr.service";

const USAGE: &str = "usage: daily-job-alert --alertmanager 127.0.0.1:<port> --vm 127.0.0.1:<port> fire|resolve <unit>";

/// Why the handler did not post.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// The command line, the unit name or an address was refused; nothing
    /// was posted (exit 2).
    Refused(String),
    /// Alertmanager did not take the alert within the retries (exit 1). The
    /// metrics were pushed all the same; the text says whether they were
    /// taken.
    NotPosted(String),
    /// Alertmanager took the alert, VictoriaMetrics did not take the
    /// metrics within the retries (exit 1).
    NotPushed(String),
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
    Macro,
    Kr,
}

const VENUE_TEMPLATES: &[Kind] = &[Kind::Seal, Kind::Archiver, Kind::Audit];

impl Kind {
    /// The `job` label of the metrics: the template's name.
    fn name(self) -> &'static str {
        match self {
            Kind::Seal => "md-lake-seal",
            Kind::Archiver => "md-archiver",
            Kind::Audit => "crypto-lake-audit",
            Kind::Export => "oms-export",
            Kind::Macro => "macro",
            Kind::Kr => "kr",
        }
    }

    fn firing_for(self) -> Duration {
        match self {
            Kind::Macro | Kind::Kr => FIVE_DAY_FIRING_FOR,
            Kind::Seal | Kind::Archiver | Kind::Audit | Kind::Export => FIRING_FOR,
        }
    }
}

struct Job<'a> {
    unit: &'a str,
    kind: Kind,
    venue: Option<&'a str>,
}

/// The job of a unit name, or why it is refused.
fn job(unit: &str) -> Result<Job<'_>, String> {
    for (name, kind) in [
        (EXPORT_UNIT, Kind::Export),
        (MACRO_UNIT, Kind::Macro),
        (KR_UNIT, Kind::Kr),
    ] {
        if unit == name {
            return Ok(Job {
                unit,
                kind,
                venue: None,
            });
        }
    }
    let refused = || format!("unit {unit:?} is not one of the six daily jobs");
    let (template, venue) = unit
        .strip_suffix(".service")
        .and_then(|r| r.split_once('@'))
        .ok_or_else(refused)?;
    let kind = VENUE_TEMPLATES
        .iter()
        .copied()
        .find(|k| k.name() == template)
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

/// The Alertmanager or VictoriaMetrics address (`flag`): a loopback
/// address and port only.
fn loopback(flag: &str, v: &str) -> Result<SocketAddr, String> {
    let addr: SocketAddr = v
        .parse()
        .map_err(|_| format!("{flag} {v:?} is not an address and port; {USAGE}"))?;
    if !addr.ip().is_loopback() {
        return Err(format!("{flag} {addr} is not a loopback address"));
    }
    Ok(addr)
}

/// `Result` and `ExecMainStatus` of the `systemctl show` output; `None`
/// unless both are there and plain (a lower-case word, a number).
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

/// The annotations: which job (`summary`), the next step (`action`), how it
/// ended (`detail`).
fn annotations(job: &Job, mode: Mode, outcome: Option<&(String, u32)>) -> Value {
    let what = match job.kind {
        Kind::Seal => "레이크 봉인",
        Kind::Archiver => "아카이버(L1 만들기)",
        Kind::Audit => "레이크 감사(verify와 qdp 감사기)",
        Kind::Export => "저널 내보내기",
        Kind::Macro => "거시지표 수집",
        Kind::Kr => "한국 데이터 수집",
    };
    let unit = job.unit;
    if mode == Mode::Resolve {
        return json!({"summary": format!("{what} 다시 성공")});
    }
    // `ExecMainStatus` is an exit code only after `exit-code`; after a kill
    // or a timeout it may be the signal. A failed dependency (a mount, a
    // `Requires=`) starts the handler without a run, so the unit still
    // holds the last run's `success`.
    let how = match outcome {
        Some((result, _)) if result == "success" => "작업이 돌지 못함(의존 단위·마운트 실패 등, Result는 앞 실행의 success)".to_string(),
        Some((result, status)) if result == "exit-code" => {
            format!("Result={result}, 종료 코드 {status}")
        }
        Some((result, status)) => format!("Result={result}, ExecMainStatus={status}"),
        None => "Result와 종료 코드를 읽지 못함(systemctl show 실패)".to_string(),
    };
    let more = match job.kind {
        Kind::Seal => "",
        Kind::Archiver => {
            " 메모리 상한(Result=oom-kill)이면 quant-data-platform docs/runbook.md의 아카이버 손 실행(더 높은 MemoryMax)으로 한 번 돌린다."
        }
        Kind::Audit => " 종료 코드의 뜻은 quant-data-platform docs/runbook.md의 레이크 감사.",
        Kind::Export => " 종료 코드의 뜻은 quant-data-platform docs/runbook.md의 내보내기.",
        Kind::Macro | Kind::Kr => {
            " 종료 코드: 1 예상하지 못한 오류, 2 설정 오류, 3 다른 실행이 도는 중, 4 지표나 로그 전송 실패."
        }
    };
    json!({
        "summary": format!("{what} 실패"),
        "action": format!("systemctl status {unit}와 journalctl -u {unit}로 원인을 본다.{more}"),
        "detail": how,
    })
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
        Mode::Fire => now.checked_add(job.kind.firing_for()),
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
        "annotations": annotations(job, mode, outcome),
        "startsAt": starts,
        "endsAt": ends,
    }]);
    Ok(alert.to_string())
}

/// What `systemctl show` printed about the run, each `None` when systemd
/// printed `[not set]`, `infinity`, an empty value or anything that is not
/// a whole number.
#[derive(Debug, Default)]
struct Usage {
    /// `ExecMainStartTimestampMonotonic`, `ExecMainExitTimestampMonotonic`:
    /// microseconds on the monotonic clock, 0 when not set.
    start_us: Option<u64>,
    exit_us: Option<u64>,
    memory_peak: Option<u64>,
    memory_max: Option<u64>,
    cpu_ns: Option<u64>,
}

fn usage(show: &str) -> Usage {
    let mut u = Usage::default();
    for (key, v) in show.lines().filter_map(|l| l.split_once('=')) {
        let n = v.parse::<u64>().ok();
        match key {
            "ExecMainStartTimestampMonotonic" => u.start_us = n,
            "ExecMainExitTimestampMonotonic" => u.exit_us = n,
            "MemoryPeak" => u.memory_peak = n,
            "MemoryMax" => u.memory_max = n,
            "CPUUsageNSec" => u.cpu_ns = n,
            _ => {}
        }
    }
    u
}

/// The job's gauges in the Prometheus text format, each with the wall
/// clock's time in milliseconds. The label values are the template's name
/// and a venue of `[a-z0-9_-]+` (checked by [`job`]): nothing to escape.
fn metrics(job: &Job, mode: Mode, now: SystemTime, u: &Usage) -> Result<String, String> {
    let ms = now
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| u64::try_from(d.as_millis()).ok())
        .ok_or("the wall clock is before 1970 or out of range")?;
    let secs = (ms / 1000).to_string();
    let labels = match job.venue {
        Some(v) => format!("job=\"{}\",venue=\"{v}\"", job.kind.name()),
        None => format!("job=\"{}\"", job.kind.name()),
    };
    let ok = mode == Mode::Resolve;
    let mut rows: Vec<(&str, String)> = vec![
        ("daily_job_last_end_ts", secs.clone()),
        ("daily_job_last_ok", u8::from(ok).to_string()),
    ];
    if ok {
        rows.push(("daily_job_last_success_ts", secs));
    }
    // 0 is systemd's "not set"; an exit before the start belongs to an
    // earlier run.
    if let (Some(start), Some(exit)) = (u.start_us, u.exit_us)
        && start > 0
        && exit >= start
    {
        rows.push((
            "daily_job_duration_seconds",
            ((exit - start) as f64 / 1e6).to_string(),
        ));
    }
    let gauges = [
        (
            "daily_job_memory_peak_bytes",
            u.memory_peak.map(|b| b.to_string()),
        ),
        (
            "daily_job_memory_max_bytes",
            u.memory_max.map(|b| b.to_string()),
        ),
        (
            "daily_job_cpu_seconds",
            u.cpu_ns.map(|ns| (ns as f64 / 1e9).to_string()),
        ),
    ];
    rows.extend(gauges.into_iter().filter_map(|(name, v)| Some((name, v?))));
    Ok(rows
        .into_iter()
        .map(|(name, v)| format!("{name}{{{labels}}} {v} {ms}\n"))
        .collect())
}

/// One POST; the HTTP status of the answer.
fn post_once(
    addr: SocketAddr,
    path: &str,
    content_type: &str,
    body: &str,
    limit: Duration,
) -> Result<u16, String> {
    let end = Instant::now() + limit;
    let left = || {
        end.checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or_else(|| "timed out".to_string())
    };
    let mut s = TcpStream::connect_timeout(&addr, left()?).map_err(|e| format!("connect: {e}"))?;
    let request = format!(
        "POST {path} HTTP/1.1\r\nHost: {addr}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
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

/// Where a POST goes: the path, the body's type, and the words of the
/// error when it is not taken.
struct Target {
    path: &'static str,
    content_type: &'static str,
    who: &'static str,
    what: &'static str,
}

const ALERT: Target = Target {
    path: ALERTS_PATH,
    content_type: "application/json",
    who: "Alertmanager",
    what: "the alert",
};

const METRICS: Target = Target {
    path: METRICS_PATH,
    content_type: "text/plain",
    who: "VictoriaMetrics",
    what: "the job metrics",
};

/// Posts `body` until the server answers 2xx, within `retry`.
fn post(addr: SocketAddr, to: &Target, body: &str, retry: &Retry) -> Result<(), String> {
    let start = Instant::now();
    let left = || retry.total.saturating_sub(start.elapsed());
    let mut last = "no attempt within the total time".to_string();
    for attempt in 1..=retry.attempts {
        // After `total` each attempt times out at once.
        match post_once(
            addr,
            to.path,
            to.content_type,
            body,
            retry.per_try.min(left()),
        ) {
            Ok(code) if (200..300).contains(&code) => return Ok(()),
            Ok(code) => last = format!("attempt {attempt}: HTTP {code}"),
            Err(e) => last = format!("attempt {attempt}: {e}"),
        }
        if attempt < retry.attempts {
            std::thread::sleep(retry.pause.min(left()));
        }
    }
    Err(format!(
        "{} at {addr} did not take {}: {last}",
        to.who, to.what
    ))
}

/// `--alertmanager <addr> --vm <addr> fire|resolve <unit>`. `show` gives the
/// output of `systemctl show` for the unit with the properties `Result`,
/// `ExecMainStatus`, `ExecMainStartTimestampMonotonic`,
/// `ExecMainExitTimestampMonotonic`, `MemoryPeak`, `MemoryMax`,
/// `CPUUsageNSec` (`None` when it failed: the alert is posted without the
/// first two and the metrics without the rest). `now` is the wall clock.
///
/// The alert is posted first; the metrics are pushed after it, also when
/// it was not taken.
pub fn run(
    args: &[String],
    show: impl FnOnce(&str) -> Option<String>,
    now: SystemTime,
    retry: &Retry,
) -> Result<(), Failure> {
    let [am_flag, am, vm_flag, vm, mode, unit] = args else {
        return Err(Failure::Refused(USAGE.into()));
    };
    if am_flag != "--alertmanager" || vm_flag != "--vm" {
        return Err(Failure::Refused(USAGE.into()));
    }
    let am = loopback(am_flag, am).map_err(Failure::Refused)?;
    let vm = loopback(vm_flag, vm).map_err(Failure::Refused)?;
    let mode = match mode.as_str() {
        "fire" => Mode::Fire,
        "resolve" => Mode::Resolve,
        _ => return Err(Failure::Refused(USAGE.into())),
    };
    let job = job(unit).map_err(Failure::Refused)?;
    let shown = show(job.unit);
    let state = match mode {
        Mode::Fire => shown.as_deref().and_then(outcome),
        Mode::Resolve => None,
    };
    let body = body(&job, mode, now, state.as_ref()).map_err(Failure::NotPosted)?;
    let gauges = metrics(&job, mode, now, &usage(shown.as_deref().unwrap_or("")))
        .map_err(Failure::NotPosted)?;
    let posted = post(am, &ALERT, &body, retry);
    let pushed = post(vm, &METRICS, &gauges, retry);
    match (posted, pushed) {
        (Ok(()), Ok(())) => Ok(()),
        (Ok(()), Err(m)) => Err(Failure::NotPushed(m)),
        (Err(a), Ok(())) => Err(Failure::NotPosted(format!("{a} (the metrics were pushed)"))),
        (Err(a), Err(m)) => Err(Failure::NotPosted(format!("{a}; {m}"))),
    }
}
