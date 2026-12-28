//! Rule rules (ADR-035 D7, ADR-037): the vmalert rule files and the scrape
//! config. R1 every metric name is in the catalogue, R3 every label is
//! known, R4 every function is allowed (all three and R9's job names also in
//! the `query` calls of the annotation templates, ADR-049), R5 every alert has a severity and a
//! summary and one Watchdog exists, R6 the OMS, projector,
//! journal-gauge and watcher rules of every trading venue, R7 the design's
//! journal rules, every watcher rule but `WatcherDown`, the host memory and swap alerts, the missed-evaluation alert, and the intervals of the groups
//! that hold the pinned rules, R8 log groups are `vlogs` and metric groups are not, R9 the scrape
//! jobs, the job names the rules use and the memory alert's caps, R12 the
//! hold alert classes, R13 the trading venues are the watcher's; U8 also
//! covers scrape targets. The lake and market-data rules are files of
//! quant-data-platform and checked there.

use std::collections::BTreeSet;

use serde_json::Value;

use crate::catalogue::Catalogue;
use crate::expr::{self, FUNCTIONS};
use crate::tree::{Finding, Parsed, Tree, finding};
use crate::units::{MEMORY_MAX, flag_values, loopback_port, size};

const METRICS_DIR: &str = "deploy/observability/vmalert/metrics/";
const LOGS_DIR: &str = "deploy/observability/vmalert/logs/";
const SCRAPE: &str = "deploy/observability/victoriametrics/scrape.json";
const VENUES: &str = "deploy/observability/venues.toml";

const SEVERITIES: &[&str] = &["P1", "P2", "P3"];
const WATCHDOG: &str = "Watchdog";
/// R5: the Watchdog's file and group (R7 pins the group's interval).
const WATCHDOG_AT: (&str, &str) = ("system.rules.json", "watchdog");

/// R5: the rule groups of quant-data-platform. vmalert loads both
/// repositories' files together, and one group name stands for one group.
const QDP_GROUPS: &[&str] = &[
    "kr",
    "lake",
    "lake-audit",
    "lake-dag",
    "lake-dag-stream",
    "lake-recording",
    "macro",
    "macro-recording",
    "market-data",
    "market-data-baseline",
    "md-logs",
    "md-logs-recording",
];

/// R6: per trading account (`trading` in `venues.toml`), one alert of each
/// name, with this severity, in this file and group, no `for`, and this
/// expression with `<V>` and `<A>` replaced by its venue and account: the OMS's liveness (design §8.3 B3), the projector that is its only witness, the
/// journal gauge the days-left rules read (design R4 SHOULD 2), and the
/// watcher (design §8.3 P1 "모니터링 상실": a dead watcher neither kills a
/// silent OMS nor reconciles).
const TRADING_PER_ACCOUNT: &[PerAccount] = &[
    (
        "JournalDiskGaugeMissing",
        "P2",
        "oms.rules.json",
        "oms",
        "absent_over_time(journal_disk_free_bytes{venue=\"<V>\",account=\"<A>\"}[5m])",
    ),
    (
        "OmsDown",
        "P1",
        "oms.rules.json",
        "oms",
        "max by (venue, account) (max_over_time(oms_up{venue=\"<V>\",account=\"<A>\"}[30s])) == 0",
    ),
    (
        "ProjectorDown",
        "P2",
        "oms.rules.json",
        "oms",
        "absent_over_time(projector_caught_up{venue=\"<V>\",account=\"<A>\"}[2m])",
    ),
    (
        "WatcherDown",
        "P1",
        "watcher.rules.json",
        "watcher",
        "absent_over_time(watcher_up{venue=\"<V>\",account=\"<A>\"}[1m])",
    ),
];
/// R13: the file whose arm `=> "<V>",` (`Network::venue`) labels the watcher's
/// series; a trading venue the watcher does not label has no watcher.
const WATCHER_VENUES: &str = "crates/watcher/src/config.rs";

/// R7: the design's journal and watcher rules, the host memory
/// and swap alerts (ADR-047) and the one alert of a missed evaluation
/// (ADR-049): (file, group, alert or record, expr, for, severity).
type DesignRule = (
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    Option<&'static str>,
    Option<&'static str>,
);
const DESIGN: &[DesignRule] = &[
    // The journal file system (design R4 SHOULD 2).
    (
        "oms.rules.json",
        "journal-recording",
        "journal_disk_days_left",
        "journal_disk_free_bytes / clamp_min(-deriv(journal_disk_free_bytes[24h]) * 86400, 1)",
        None,
        None,
    ),
    (
        "oms.rules.json",
        "oms",
        "JournalDiskDaysLeftLow",
        "journal_disk_days_left < 7 and on(venue, account) (time() - tfirst_over_time(journal_disk_free_bytes[24h])) > 43200",
        Some("10m"),
        Some("P2"),
    ),
    (
        "oms.rules.json",
        "oms",
        "JournalDiskDaysLeftCritical",
        "journal_disk_days_left < 2 and on(venue, account) (time() - tfirst_over_time(journal_disk_free_bytes[24h])) > 43200",
        Some("10m"),
        Some("P1"),
    ),
    // The watcher's API key (design R5 SHOULD 4: under 14 days = P2).
    (
        "watcher.rules.json",
        "watcher",
        "WatcherApiKeyExpiring",
        "min by (venue, account) (watcher_api_key_days_left) < 14",
        None,
        Some("P2"),
    ),
    // The watcher's P1 states (design §8.3 P1 "불일치", "킬 스위치 실행"),
    // each at once: a kill under way, a kill that owes the OMS its halt
    // (the OMS may trade without a latch), an open mismatch, a key Bybit
    // rejects (no reconciliation and no cancel-all).
    (
        "watcher.rules.json",
        "watcher",
        "WatcherMismatchActive",
        "max by (venue, account, check) (watcher_mismatch_active) > 0",
        None,
        Some("P1"),
    ),
    (
        "watcher.rules.json",
        "watcher",
        "WatcherKillActive",
        "max by (venue, account) (watcher_kill_active) > 0",
        None,
        Some("P1"),
    ),
    (
        "watcher.rules.json",
        "watcher",
        "WatcherKillHaltOwed",
        "max by (venue, account) (watcher_kill_halt_owed) > 0",
        None,
        Some("P1"),
    ),
    (
        "watcher.rules.json",
        "watcher",
        "WatcherAuthRejected",
        "max by (venue, account) (watcher_auth_rejected) > 0",
        None,
        Some("P1"),
    ),
    // The watcher's P2 states (runbook §9): the public IP, a check or the
    // heartbeat that stopped, W5 unarmed outside a kill, its journal, its
    // own Telegram path. The thresholds and times are 판단(모델 아님).
    (
        "watcher.rules.json",
        "watcher",
        "WatcherPublicIpNotOk",
        "min by (venue, account) (watcher_public_ip_ok) == 0",
        Some("2m"),
        Some("P2"),
    ),
    (
        "watcher.rules.json",
        "watcher",
        "WatcherCheckStale",
        "max by (venue, account, check) (watcher_check_age_s) > 30",
        Some("1m"),
        Some("P2"),
    ),
    (
        "watcher.rules.json",
        "watcher",
        "WatcherHeartbeatStale",
        "time() - max by (venue, account) (watcher_heartbeat_ok_ts) > 30",
        Some("1m"),
        Some("P2"),
    ),
    (
        "watcher.rules.json",
        "watcher",
        "WatcherW5Unarmed",
        "max by (venue, account) (watcher_w5_armed) == 0 and on(venue, account) max by (venue, account) (watcher_kill_active) == 0",
        Some("5m"),
        Some("P2"),
    ),
    (
        "watcher.rules.json",
        "watcher",
        "WatcherJournalError",
        "max by (venue, account) (watcher_journal_error) > 0",
        None,
        Some("P2"),
    ),
    (
        "watcher.rules.json",
        "watcher",
        "WatcherAlertsFailing",
        "max by (venue, account) (increase(watcher_alert_failures_total[10m])) > 0",
        None,
        Some("P2"),
    ),
    (
        "watcher.rules.json",
        "watcher",
        "WatcherAlertsDropped",
        "max by (venue, account) (increase(watcher_alerts_dropped_total[10m])) > 0",
        None,
        Some("P2"),
    ),
    (
        "system.rules.json",
        "system",
        "HostMemoryLow",
        "host_memory_available_bytes < 0.1 * host_memory_total_bytes",
        Some("10m"),
        Some("P2"),
    ),
    (
        "system.rules.json",
        "system",
        "HostSwapHigh",
        "host_swap_total_bytes - host_swap_free_bytes > 0.8 * host_swap_total_bytes",
        Some("30m"),
        Some("P3"),
    ),
    // One alert whatever the number of rule groups that missed (ADR-049):
    // the counter has a series per group and Telegram shows one line each.
    (
        "system.rules.json",
        "system",
        "VmalertIterationMissed",
        "count(increase(vmalert_iteration_missed_total[10m]) > 0)",
        None,
        Some("P2"),
    ),
];
/// R7: the groups that hold an R6, R7 or Watchdog rule, and their
/// interval. `None`: no interval, or the default it stands for.
const GROUP_INTERVALS: &[(&str, &str, Option<&str>)] = &[
    ("system.rules.json", "watchdog", None),
    ("system.rules.json", "system", None),
    ("oms.rules.json", "journal-recording", Some("1m")),
    ("oms.rules.json", "oms", None),
    ("oms.rules.json", "projector", None),
    ("watcher.rules.json", "watcher", None),
];
/// R12: the hold alert classes (design §8.3). Every reason of `HoldReason`
/// that `Core::holds(None)` returns is in exactly one class, and each class
/// is the reason list of one pinned alert. Latched: pages at once, also
/// for a stopped OMS; a person clears it, except `storage_low`, which
/// clears by itself at the next disk measurement once space is made. The
/// gate (`unmonitored`): on at every start until the watcher's first
/// heartbeat. Passing: clears by itself. Operator: a person did it.
const LATCHED: &[&str] = &[
    "kill_latched",
    "watcher_mismatch",
    "venue_change",
    "reducing",
    "mismatch",
    "storage_low",
];
const GATE: &[&str] = &["unmonitored"];
const PASSING: &[&str] = &[
    "link_down",
    "resync",
    "in_doubt",
    "no_config",
    "venue_setting",
    "account_mode",
];
const OPERATOR: &[&str] = &["operator_account"];
/// Reasons only a strategy's holds carry (`core.rs` adds them for a given
/// strategy): the projector, which asks for the account, never pushes them.
const STRATEGY_ONLY: &[&str] = &["operator_strategy", "strategy_link"];
/// (alert, class, for, severity, gated on `oms_up`). The passing classes
/// alert only for a running OMS: `oms_holds` keeps the journal's last
/// state while the OMS is down, and a planned stop leaves `unmonitored` in
/// it. The gate reads `oms_up` over `OmsDown`'s 30 s window, so it is
/// exactly "not `OmsDown`": an OMS that misses some polls still pages a
/// lasting hold (one missed poll would restart the `for`).
type HoldAlert = (&'static str, &'static [&'static str], Option<&'static str>, &'static str, bool);
const HOLD_ALERTS: &[HoldAlert] = &[
    ("OmsHoldLatched", LATCHED, None, "P1", false),
    ("OmsUnmonitored", GATE, Some("2m"), "P1", true),
    ("OmsHoldLasting", PASSING, Some("5m"), "P1", true),
    ("OmsOperatorHalt", OPERATOR, None, "P3", false),
];
const OMS_UP_GATE: &str = " and on(venue, account) max by (venue, account) (max_over_time(oms_up[30s])) == 1";
const MODEL: &str = "crates/oms-core/src/model.rs";

/// vmalert-metrics' `-evaluationInterval` (U11 pins it): what a group
/// without an interval is evaluated at.
const DEFAULT_INTERVAL: &str = "10s";

/// R9: the scrape jobs. Each reads the listener of its unit `<job>.service`.
pub const SCRAPE_JOBS: &[&str] = &[
    "victoriametrics",
    "victorialogs",
    "vmalert-metrics",
    "vmalert-logs",
    "alertmanager",
];
const SCRAPE_INTERVAL: &str = "15s";
/// R9: the alert that compares each scraped job's memory with its unit's
/// `MemoryMax`.
const MEMORY_ALERT: &str = "ObsMemoryNearCap";
/// R9 (ADR-047): the alert's term for the collector, which pushes its own
/// cgroup's `memory.current` and `memory.max` (a drop-in may set another
/// venue's cap, so the cap is read, not written here). No term when the
/// collector has no limit: the right side is then absent.
pub const COLLECTOR_MEMORY_TERM: &str =
    "md_collector_memory_bytes > 0.9 * md_collector_memory_max_bytes";

/// One rule of a rule file.
pub struct Rule<'a> {
    pub file: &'a str,
    pub group: &'a str,
    /// A LogsQL rule: its expression is not scanned.
    pub vlogs: bool,
    pub v: &'a Value,
}

impl<'a> Rule<'a> {
    fn str(&self, k: &str) -> Option<&'a str> {
        self.v.get(k).and_then(Value::as_str)
    }
    pub fn alert(&self) -> Option<&'a str> {
        self.str("alert")
    }
    pub fn record(&self) -> Option<&'a str> {
        self.str("record")
    }
    pub fn expr(&self) -> Option<&'a str> {
        self.str("expr")
    }
    fn name(&self) -> &'a str {
        self.alert().or(self.record()).unwrap_or("")
    }
    fn label(&self, k: &str) -> Option<&'a str> {
        self.v
            .get("labels")
            .and_then(|l| l.get(k))
            .and_then(Value::as_str)
    }
    /// The scan of the expression and of each `query` of the annotation
    /// templates, which vmalert runs against the same storage.
    fn scans(&self) -> Vec<expr::Scan> {
        let mut out = vec![expr::scan(self.expr().unwrap_or(""))];
        for a in self
            .v
            .get("annotations")
            .and_then(Value::as_object)
            .into_iter()
            .flat_map(|m| m.values())
        {
            let (queries, errors) = expr::template_queries(a.as_str().unwrap_or(""));
            out.extend(queries.iter().map(|q| expr::scan(q)));
            out.push(expr::Scan {
                errors,
                ..Default::default()
            });
        }
        out
    }
    pub fn label_keys(&self) -> Vec<String> {
        self.v
            .get("labels")
            .and_then(Value::as_object)
            .map(|m| m.keys().cloned().collect())
            .unwrap_or_default()
    }
    fn summary(&self) -> Option<&'a str> {
        self.v
            .get("annotations")
            .and_then(|a| a.get("summary"))
            .and_then(Value::as_str)
    }
}

/// `Some(true)` for a log rule file, `Some(false)` for a metric rule file:
/// the `.json` files directly in the two directories vmalert reads.
fn rule_file(path: &str) -> Option<bool> {
    for (dir, logs) in [(METRICS_DIR, false), (LOGS_DIR, true)] {
        if let Some(rest) = path.strip_prefix(dir) {
            return (!rest.contains('/') && rest.ends_with(".json")).then_some(logs);
        }
    }
    None
}

pub fn norm(e: &str) -> String {
    e.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Every well-formed rule of the rule files, and the R5 and R8 findings of
/// their shape.
pub fn collect(p: &Parsed) -> (Vec<Rule<'_>>, Vec<Finding>) {
    let (mut rules, mut out) = (Vec::new(), Vec::new());
    let mut names: BTreeSet<&str> = QDP_GROUPS.iter().copied().collect();
    for (path, doc) in &p.json {
        let Some(logs) = rule_file(path) else {
            continue;
        };
        let Some(groups) = doc.get("groups").and_then(Value::as_array) else {
            finding(&mut out, path, "R5", "no groups list");
            continue;
        };
        for (gi, g) in groups.iter().enumerate() {
            let name = g.get("name").and_then(Value::as_str).unwrap_or("");
            let list = g.get("rules").and_then(Value::as_array);
            if name.is_empty() || list.is_none() {
                finding(
                    &mut out,
                    path,
                    "R5",
                    format!("group {} needs a name and a rules list", gi + 1),
                );
                continue;
            }
            if !names.insert(name) {
                finding(
                    &mut out,
                    path,
                    "R5",
                    format!("group {name} is given twice (quant-data-platform has {QDP_GROUPS:?})"),
                );
            }
            let kind = g.get("type");
            let vlogs = logs || kind.and_then(Value::as_str) == Some("vlogs");
            match (logs, kind) {
                (true, Some(k)) if k == "vlogs" => {}
                (true, _) => finding(
                    &mut out,
                    path,
                    "R8",
                    format!("group {name} under {LOGS_DIR} must have \"type\": \"vlogs\""),
                ),
                (false, Some(k)) => finding(
                    &mut out,
                    path,
                    "R8",
                    format!("group {name} under {METRICS_DIR} must have no type (found {k})"),
                ),
                (false, None) => {}
            }
            for (ri, v) in list.into_iter().flatten().enumerate() {
                let r = Rule {
                    file: path,
                    group: name,
                    vlogs,
                    v,
                };
                let one_kind = r.alert().is_some() != r.record().is_some();
                if !one_kind || r.expr().is_none_or(|e| e.trim().is_empty()) {
                    finding(
                        &mut out,
                        path,
                        "R5",
                        format!(
                            "rule {} of group {name} needs alert or record (one of them) and an expr",
                            ri + 1
                        ),
                    );
                    continue;
                }
                rules.push(r);
            }
        }
    }
    (rules, out)
}

pub fn check(t: &Tree, p: &Parsed, cat: &Catalogue, out: &mut Vec<Finding>) {
    let (rules, shape) = collect(p);
    out.extend(shape);
    names_labels_functions(&rules, cat, out);
    r5_alerts(&rules, out);
    if let Some(v) = r13_trading(t, p, out) {
        r6_per_account(v, &rules, out);
    }
    r7_design(p, &rules, out);
    r12_holds(t, &rules, out);
    r9_scrape(p, &rules, out);
}

fn names_labels_functions(rules: &[Rule], cat: &Catalogue, out: &mut Vec<Finding>) {
    for (r, s) in rules
        .iter()
        .filter(|r| !r.vlogs)
        .flat_map(|r| r.scans().into_iter().map(move |s| (r, s)))
    {
        let name = r.name();
        for n in &s.names {
            if !cat.has(n) {
                finding(
                    out,
                    r.file,
                    "R1",
                    format!("{name}: {n} is in no part of the metric catalogue"),
                );
            }
        }
        for l in &s.labels {
            if !cat.knows_label(l) {
                finding(
                    out,
                    r.file,
                    "R3",
                    format!("{name}: label {l} is a label of no catalogue entry"),
                );
            }
        }
        for f in &s.functions {
            if !FUNCTIONS.contains(&f.as_str()) {
                finding(
                    out,
                    r.file,
                    "R4",
                    format!("{name}: function {f} is not allowed"),
                );
            }
        }
        for e in &s.errors {
            finding(out, r.file, "R4", format!("{name}: {e}"));
        }
    }
}

fn r5_alerts(rules: &[Rule], out: &mut Vec<Finding>) {
    let mut watchdogs = 0;
    for r in rules {
        let Some(name) = r.alert() else { continue };
        if name == WATCHDOG {
            watchdogs += 1;
            let (file, group) = WATCHDOG_AT;
            if norm(r.expr().unwrap_or("")) != "vector(1)"
                || r.label("severity") != Some("watchdog")
                || r.v.get("for").is_some()
                || r.file != format!("{METRICS_DIR}{file}")
                || r.group != group
            {
                finding(
                    out,
                    r.file,
                    "R5",
                    format!(
                        "Watchdog must have expr vector(1), severity watchdog and no for, in {file} group {group}"
                    ),
                );
            }
            continue;
        }
        match r.label("severity") {
            Some(s) if SEVERITIES.contains(&s) => {}
            Some(s) => finding(
                out,
                r.file,
                "R5",
                format!("{name}: severity {s} is not P1, P2 or P3"),
            ),
            None => finding(out, r.file, "R5", format!("{name} has no labels.severity")),
        }
        if r.summary().is_none_or(|s| s.trim().is_empty()) {
            finding(
                out,
                r.file,
                "R5",
                format!("{name} has no annotations.summary"),
            );
        }
        if r.v["annotations"]["action"].as_str().is_none_or(|s| s.trim().is_empty()) {
            finding(out, r.file, "R5", format!("{name} has no annotations.action: what the reader should do"));
        }
    }
    if watchdogs != 1 {
        finding(
            out,
            METRICS_DIR,
            "R5",
            format!("exactly one Watchdog alert must exist (found {watchdogs})"),
        );
    }
}

/// (venue, account)
type Account = (String, String);

fn trading_accounts(p: &Parsed) -> Option<Vec<Account>> {
    let text = |v: &toml::Value, key: &str| {
        v.get(key)?.as_str().filter(|s| !s.is_empty()).map(str::to_string)
    };
    p.toml
        .get(VENUES)?
        .get("trading")?
        .as_array()?
        .iter()
        .map(|v| Some((text(v, "venue")?, text(v, "account")?)))
        .collect()
}

/// The trading accounts, when each venue is one the watcher labels.
fn r13_trading(t: &Tree, p: &Parsed, out: &mut Vec<Finding>) -> Option<Vec<Account>> {
    let Some(accounts) = trading_accounts(p).filter(|v| !v.is_empty()) else {
        finding(
            out,
            VENUES,
            "R13",
            "trading must be a non-empty list of { venue, account }: the accounts an OMS on this PC trades",
        );
        return None;
    };
    for (v, _) in &accounts {
        let literal = format!("=> \"{v}\",");
        if !t.files.get(WATCHER_VENUES).is_some_and(|s| s.contains(&literal)) {
            finding(
                out,
                VENUES,
                "R13",
                format!(
                    "trading venue {v}: {WATCHER_VENUES} has no {literal}, so no watcher reconciles it"
                ),
            );
        }
    }
    Some(accounts)
}

type PerAccount = (&'static str, &'static str, &'static str, &'static str, &'static str);

fn r6_per_account(accounts: Vec<Account>, rules: &[Rule], out: &mut Vec<Finding>) {
    for &(name, severity, file, group, template) in TRADING_PER_ACCOUNT {
        let path = format!("{METRICS_DIR}{file}");
        let found: Vec<&Rule> = rules
            .iter()
            .filter(|r| !r.vlogs && r.alert() == Some(name))
            .collect();
        for (v, a) in &accounts {
            let mine: Vec<&&Rule> = found
                .iter()
                .filter(|r| r.label("venue") == Some(v.as_str()) && r.label("account") == Some(a.as_str()))
                .collect();
            let [r] = mine[..] else {
                finding(
                    out,
                    METRICS_DIR,
                    "R6",
                    format!(
                        "{v} {a} needs exactly one {name} alert with labels.venue = {v} and labels.account = {a} (found {})",
                        mine.len()
                    ),
                );
                continue;
            };
            let want = template.replace("<V>", v).replace("<A>", a);
            if norm(r.expr().unwrap_or("")) != want
                || r.label("severity") != Some(severity)
                || r.v.get("for").is_some()
                || r.file != path
                || r.group != group
            {
                finding(
                    out,
                    r.file,
                    "R6",
                    format!(
                        "{name} of {v} {a} must be in {path} group {group} with severity {severity}, no for, and expr {want}"
                    ),
                );
            }
        }
        for r in &found {
            let own = (r.label("venue"), r.label("account"));
            if !accounts.iter().any(|(v, a)| own == (Some(v.as_str()), Some(a.as_str()))) {
                finding(
                    out,
                    r.file,
                    "R6",
                    format!(
                        "{name} for {own:?}, which venues.toml does not list"
                    ),
                );
            }
        }
    }
}

/// The rule `name` exists once, in this file and group, with exactly this
/// expression, `for` and severity.
fn pin(rules: &[Rule], rule: &'static str, d: DesignRule, want: &str, out: &mut Vec<Finding>) {
    let (file, group, name, _, want_for, severity) = d;
    let path = format!("{METRICS_DIR}{file}");
    let found: Vec<&Rule> = rules.iter().filter(|r| r.name() == name).collect();
    let [r] = found[..] else {
        finding(
            out,
            &path,
            rule,
            format!(
                "the design rule {name} must exist once (found {})",
                found.len()
            ),
        );
        return;
    };
    let got_for = r.v.get("for").and_then(Value::as_str);
    if r.file != path
        || r.group != group
        || norm(r.expr().unwrap_or("")) != want
        || got_for != want_for
        || r.label("severity") != severity
    {
        finding(
            out,
            r.file,
            rule,
            format!(
                "{name} must be in {path} group {group} with expr {want}, for {want_for:?}, severity {severity:?}"
            ),
        );
    }
}

fn r7_design(p: &Parsed, rules: &[Rule], out: &mut Vec<Finding>) {
    for &d in DESIGN {
        pin(rules, "R7", d, d.3, out);
    }
    for &(file, group, interval) in GROUP_INTERVALS {
        let path = format!("{METRICS_DIR}{file}");
        // A missing group leaves its pinned rules in another group: their
        // R5, R6 or R7 finding.
        let got = p
            .json
            .get(&path)
            .and_then(|d| d.get("groups"))
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .find(|g| g.get("name").and_then(Value::as_str) == Some(group))
            .and_then(|g| g.get("interval"));
        let ok = match interval {
            Some(i) => got.and_then(Value::as_str) == Some(i),
            None => got.is_none_or(|x| x.as_str() == Some(DEFAULT_INTERVAL)),
        };
        if !ok {
            let want = interval.unwrap_or("absent (the default 10s)");
            finding(
                out,
                &path,
                "R7",
                format!("group {group} must have interval {want} (found {got:?})"),
            );
        }
    }
}

/// The variants of `pub enum HoldReason { … }` in snake_case: the
/// identifiers that begin a line of its body and are followed by `,` or `(`
/// (`rename_all = "snake_case"`).
fn hold_reasons(text: &str) -> Option<Vec<String>> {
    let body = &text[text.find("pub enum HoldReason {")?..];
    let body = &body[..body.find("\n}")?];
    let mut out = Vec::new();
    for line in body.lines().skip(1) {
        let l = line.trim_start();
        let end = l
            .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .unwrap_or(l.len());
        let (id, rest) = l.split_at(end);
        if id.starts_with(|c: char| c.is_ascii_uppercase())
            && (rest.starts_with(',') || rest.starts_with('('))
        {
            let mut snake = String::new();
            for (i, c) in id.chars().enumerate() {
                if c.is_ascii_uppercase() && i > 0 {
                    snake.push('_');
                }
                snake.push(c.to_ascii_lowercase());
            }
            out.push(snake);
        }
    }
    Some(out)
}

/// The R12 partition: every reason of `reasons` but the strategy-only ones
/// is in exactly one class of `alerts`, and every class name is such a
/// reason.
fn partition(reasons: &[String], alerts: &[HoldAlert]) -> Vec<String> {
    let classed: Vec<&str> = alerts.iter().flat_map(|a| a.1.iter().copied()).collect();
    let mut out = Vec::new();
    for r in reasons.iter().filter(|r| !STRATEGY_ONLY.contains(&r.as_str())) {
        let n = classed.iter().filter(|c| **c == r.as_str()).count();
        if n != 1 {
            out.push(format!("hold reason {r} is in {n} hold alert classes (exactly one)"));
        }
    }
    for c in &classed {
        if !reasons.iter().any(|r| r == c) || STRATEGY_ONLY.contains(c) {
            out.push(format!(
                "{c} is in a hold alert class but Core::holds(None) has no such reason"
            ));
        }
    }
    out
}

fn r12_holds(t: &Tree, rules: &[Rule], out: &mut Vec<Finding>) {
    match t.files.get(MODEL).and_then(|s| hold_reasons(s)) {
        None => finding(
            out,
            MODEL,
            "R12",
            "no `pub enum HoldReason { … }` to read the hold reasons from",
        ),
        Some(reasons) => {
            for text in partition(&reasons, HOLD_ALERTS) {
                finding(out, MODEL, "R12", text);
            }
        }
    }
    if GATE != ["unmonitored"] {
        finding(
            out,
            METRICS_DIR,
            "R12",
            "the gate class must be exactly unmonitored (on at every start)",
        );
    }
    for &(name, class, want_for, severity, gated) in HOLD_ALERTS {
        let mut want = format!(
            "max by (venue, account, reason) (oms_holds{{reason=~\"{}\"}}) > 0",
            class.join("|")
        );
        if gated {
            want.push_str(OMS_UP_GATE);
        }
        let d = ("oms.rules.json", "oms", name, "", want_for, Some(severity));
        pin(rules, "R12", d, &want, out);
    }
}

fn r9_scrape(p: &Parsed, rules: &[Rule], out: &mut Vec<Finding>) {
    let Some(doc) = p.json.get(SCRAPE) else {
        finding(out, SCRAPE, "R9", "missing");
        return;
    };
    let interval = doc
        .get("global")
        .and_then(|g| g.get("scrape_interval"))
        .and_then(Value::as_str);
    if interval != Some(SCRAPE_INTERVAL) {
        finding(
            out,
            SCRAPE,
            "R9",
            format!("global.scrape_interval must be {SCRAPE_INTERVAL} (found {interval:?})"),
        );
    }
    let mut jobs = Vec::new();
    for c in doc
        .get("scrape_configs")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let job = c.get("job_name").and_then(Value::as_str).unwrap_or("");
        let targets: Vec<&str> = c
            .get("static_configs")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|s| s.get("targets").and_then(Value::as_array))
            .flatten()
            .map(|t| t.as_str().unwrap_or(""))
            .collect();
        for t in &targets {
            if !loopback_port(t) {
                finding(
                    out,
                    SCRAPE,
                    "U8",
                    format!("job {job}: target {t} must be 127.0.0.1:<port>"),
                );
            }
        }
        jobs.push(job);
        // The target is the job's own unit's listener.
        let unit = format!("{job}.service");
        let listen: Vec<String> = p
            .units
            .iter()
            .filter(|u| u.name == unit)
            .flat_map(|u| {
                let mut v = flag_values(u, "httpListenAddr");
                v.extend(flag_values(u, "web.listen-address"));
                v
            })
            .collect();
        // An address off loopback, a missing unit or a listener given other
        // than once is a U rule's finding only.
        let comparable = targets.iter().all(|t| loopback_port(t))
            && listen.len() == 1
            && loopback_port(&listen[0]);
        if SCRAPE_JOBS.contains(&job) && comparable && targets != listen {
            finding(
                out,
                SCRAPE,
                "R9",
                format!(
                    "job {job}: targets {targets:?} must be the listener of {unit} ({listen:?})"
                ),
            );
        }
    }
    let got: BTreeSet<&str> = jobs.iter().copied().collect();
    let want: BTreeSet<&str> = SCRAPE_JOBS.iter().copied().collect();
    if got != want || got.len() != jobs.len() {
        finding(
            out,
            SCRAPE,
            "R9",
            format!("the scrape jobs must be {SCRAPE_JOBS:?}, each once (found {jobs:?})"),
        );
    }
    // A job name no scrape writes would keep a rule silent.
    for r in rules.iter().filter(|r| !r.vlogs) {
        for (label, op, value) in r.scans().into_iter().flat_map(|s| s.matchers) {
            if label != "job" || (op != "=" && op != "=~") {
                continue;
            }
            for j in value.split('|') {
                if !SCRAPE_JOBS.contains(&j) {
                    finding(
                        out,
                        r.file,
                        "R9",
                        format!("{}: job {j:?} is not a scrape job", r.name()),
                    );
                }
            }
        }
    }
    let mem: Vec<&Rule> = rules
        .iter()
        .filter(|r| !r.vlogs && r.alert() == Some(MEMORY_ALERT))
        .collect();
    let [r] = mem[..] else {
        finding(
            out,
            METRICS_DIR,
            "R9",
            format!("{MEMORY_ALERT} must exist once (found {})", mem.len()),
        );
        return;
    };
    // The caps are the design table's (rule U6 ties each unit to it). Whole
    // terms: a cap with more digits holds the right one as a prefix.
    let e = norm(r.expr().unwrap_or(""));
    let mut terms: BTreeSet<&str> = e.split(" or ").collect();
    for job in SCRAPE_JOBS {
        let unit = format!("{job}.service");
        let Some(cap) = MEMORY_MAX
            .iter()
            .find(|(n, _)| *n == unit)
            .and_then(|(_, c)| size(c))
        else {
            continue;
        };
        let want = format!("process_resident_memory_bytes{{job=\"{job}\"}} > 0.9 * {cap}");
        if !terms.remove(want.as_str()) {
            finding(
                out,
                r.file,
                "R9",
                format!("{MEMORY_ALERT} must hold {want} (the MemoryMax of {unit})"),
            );
        }
    }
    if !terms.remove(COLLECTOR_MEMORY_TERM) {
        finding(
            out,
            r.file,
            "R9",
            format!("{MEMORY_ALERT} must hold {COLLECTOR_MEMORY_TERM} (the collector's cgroup limit)"),
        );
    }
    for t in terms {
        finding(
            out,
            r.file,
            "R9",
            format!("{MEMORY_ALERT}: term {t} is not a cap of the design table"),
        );
    }
}

// Tests.

use crate::assert_rules;

const SYSTEM: &str = "deploy/observability/vmalert/metrics/system.rules.json";
/// The log rule file `with_log_rules` plants: no file of this repository
/// is under `LOGS_DIR` (quant-data-platform installs the one there is).
pub const LOGS: &str = "deploy/observability/vmalert/logs/planted.rules.json";

/// The real tree with a log rule file: an alert, and a record of the
/// error lines per venue.
pub fn with_log_rules() -> Tree {
    let mut t = Tree::real();
    t.set(
        LOGS,
        r#"{"groups": [{"name": "planted-logs", "type": "vlogs", "interval": "30s", "rules": [
  {"alert": "PlantedErrorLogs",
   "expr": "_time:5m service:=\"oms-projector\" level:=error | stats by (venue) count() as errors | filter errors:>0",
   "labels": {"severity": "P2"},
   "annotations": {"summary": "An error line.", "action": "Read it."}},
  {"record": "planted_error_lines_5m",
   "expr": "_time:5m service:=\"oms-projector\" level:=error | stats by (venue) count() as errors"}
]}]}"#,
    );
    let install = "deploy/observability/install.toml";
    let row = "[[file]]\nsrc = \"vmalert/logs/planted.rules.json\"\ndst = \"/etc/hl-oms-obs/vmalert/logs/planted.rules.json\"\nmode = \"0644\"\n";
    let text = format!("{}\n{row}", t.files[install]);
    t.set(install, &text);
    t
}

/// The real tree with one rule file changed through its JSON value.
fn edit(t: &mut Tree, file: &str, f: impl FnOnce(&mut Value)) {
    let mut v: Value = serde_json::from_str(&t.files[file]).unwrap();
    f(&mut v);
    t.set(file, &serde_json::to_string_pretty(&v).unwrap());
}

/// The rule named `name` (alert or record) in a rule file's value.
fn rule_mut<'a>(v: &'a mut Value, name: &str) -> &'a mut Value {
    v["groups"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .flat_map(|g| g["rules"].as_array_mut().unwrap().iter_mut())
        .find(|r| r["alert"] == name || r["record"] == name)
        .unwrap_or_else(|| panic!("no rule {name}"))
}

fn plant_rule(file: &str, name: &str, f: impl FnOnce(&mut Value), rules: &[&str]) -> Vec<Finding> {
    plant_in(Tree::real(), file, name, f, rules)
}

/// `plant_rule` in the planted log rule file.
fn plant_log_rule(f: impl FnOnce(&mut Value), rules: &[&str]) -> Vec<Finding> {
    plant_in(with_log_rules(), LOGS, "PlantedErrorLogs", f, rules)
}

fn plant_in(
    mut t: Tree,
    file: &str,
    name: &str,
    f: impl FnOnce(&mut Value),
    rules: &[&str],
) -> Vec<Finding> {
    edit(&mut t, file, |v| f(rule_mut(v, name)));
    let found = crate::check(&t);
    assert_rules(&found, rules);
    found
}

fn set_expr(file: &str, name: &str, e: &str, rules: &[&str]) -> Vec<Finding> {
    let e = e.to_string();
    plant_rule(file, name, move |r| r["expr"] = Value::String(e), rules)
}

const DROPS: &str = "sum by (venue, endpoint) (increase(obs_push_dropped_total[10m])) > 20";
/// The alert the expression cases below are put in: one that no rule pins,
/// so each case is its own rule's finding only.
const UNPINNED: &str = "OmsParkedFills";

#[test]
fn a_rule_with_an_unknown_metric_fails() {
    for e in [
        "sum by (venue, endpoint) (increase(obs_push_drop_total[10m])) > 20",
        &format!("{DROPS} or oms_no_such_metric > 0"),
        &format!("{DROPS} and on(venue) oms_no_such_metric > 0"),
        &format!("{DROPS} unless oms_no_such_metric"),
        &format!("oms_no_such_metric{{venue=\"bybit\"}} > 0 or {DROPS}"),
        &format!("{DROPS} or absent_over_time(oms_no_such_metric[5m])"),
    ] {
        let f = set_expr(OMS, UNPINNED, e, &["R1"]);
        assert_eq!(f.len(), 1, "{e}: {f:?}");
    }
    // In a pinned design rule the same name is R1 and R7.
    set_expr(
        WATCHER,
        "WatcherAuthRejected",
        "max by (venue, account) (watcher_auth_reject) > 0",
        &["R1", "R7"],
    );
    // LogsQL is not scanned: field names are not metric names.
    plant_log_rule(
        |r| r["expr"] = Value::String("_time:5m no_such_field:=1 | stats count() as n".into()),
        &[],
    );
}

const OMS: &str = "deploy/observability/vmalert/metrics/oms.rules.json";
const WATCHER: &str = "deploy/observability/vmalert/metrics/watcher.rules.json";

#[test]
fn a_rule_with_an_unknown_oms_metric_fails() {
    // A name the projector does not push (it pushes oms_position_qty).
    let f = set_expr(
        OMS,
        "OmsParkedFills",
        "max by (venue) (oms_position_value) > 0",
        &["R1"],
    );
    assert!(f[0].text.contains("oms_position_value"), "{f:?}");
    // In a pinned rule it is R1 and the pin's rule.
    set_expr(
        OMS,
        "JournalDiskDaysLeftLow",
        "journal_disk_days_lft < 7 and on(venue, account) (time() - tfirst_over_time(journal_disk_free_bytes[24h])) > 43200",
        &["R1", "R7"],
    );
    // A watcher name the watcher does not export (it exports
    // watcher_journal_error). R7 pins every watcher alert but WatcherDown.
    let f = set_expr(
        WATCHER,
        "WatcherJournalError",
        "max by (venue, account) (watcher_journal_errors) > 0",
        &["R1", "R7"],
    );
    assert!(
        f.iter().any(|x| x.rule == "R1" && x.text.contains("watcher_journal_errors")),
        "{f:?}"
    );
}

#[test]
fn an_unknown_label_or_function_fails() {
    for (e, rule) in [
        (
            "sum by (venu, endpoint) (increase(obs_push_dropped_total[10m])) > 20",
            "R3",
        ),
        (
            "sum by (venue, endpoint) (increase(obs_push_dropped_total{servce=\"x\"}[10m])) > 20",
            "R3",
        ),
        (
            "sum by (venue, endpoint) (increase_pure(obs_push_dropped_total[10m])) > 20",
            "R4",
        ),
        (
            "sum by (venue, endpoint) (obs_push_dropped_total) > 20 or histogram_quantile(0.9, obs_push_dropped_total)",
            "R4",
        ),
        ("obs_push_dropped_total by (venue) > 20", "R4"),
        (
            "sum by (venue, endpoint) (increase(obs_push_dropped_total{venue=bybit}[10m])) > 20",
            "R4",
        ),
    ] {
        set_expr(OMS, UNPINNED, e, &[rule]);
    }
    // job and instance are known without a catalogue row naming them.
    set_expr(
        OMS,
        UNPINNED,
        "sum by (venue, endpoint, instance) (increase(obs_push_dropped_total[10m])) > 20",
        &[],
    );
}

/// The real summary of `UNPINNED` followed by this template text.
fn add_to_summary(text: &str, rules: &[&str]) -> Vec<Finding> {
    let text = text.to_string();
    plant_rule(
        OMS,
        UNPINNED,
        move |r| {
            let s = format!("{} {text}", r["annotations"]["summary"].as_str().unwrap());
            r["annotations"]["summary"] = Value::String(s);
        },
        rules,
    )
}

#[test]
fn an_annotation_query_passes_the_checks_of_an_expr() {
    add_to_summary("{{ with query `max(host_memory_total_bytes{host='pc'})` }}{{ . | first | value }}{{ end }}", &[]);
    for (text, rule, names) in [
        ("{{ with query `max(host_no_such_metric)` }}x{{ end }}", "R1", "host_no_such_metric"),
        (
            "{{ with query \"max(up{job=\\\"alertmanager\\\"})\" }}x{{ end }}{{ query `host_no_such_metric` }}",
            "R1",
            "host_no_such_metric",
        ),
        ("{{ query `max(host_memory_total_bytes{hots='pc'})` }}", "R3", "hots"),
        ("{{ query `increase_pure(host_load1[10m])` }}", "R4", "increase_pure"),
        ("{{ query `max(host_load1{host=pc})` }}", "R4", "matcher"),
        ("{{ $q := `host_load1` }}{{ query $q }}", "R4", "literal"),
        ("{{ query `up{job='alertmanagr'}` }}", "R9", "alertmanagr"),
    ] {
        let f = add_to_summary(text, &[rule]);
        assert!(f.iter().all(|x| x.text.contains(UNPINNED) && x.text.contains(names)), "{text}: {f:?}");
    }
    // Every annotation, not only the summary.
    plant_rule(
        OMS,
        UNPINNED,
        |r| r["annotations"]["description"] = Value::String("{{ query `host_no_such_metric` }}".into()),
        &["R1"],
    );
    // A log rule's query is LogsQL: not scanned.
    plant_log_rule(
        |r| r["annotations"]["summary"] = Value::String("{{ query `no_such_field:=1` }}".into()),
        &[],
    );
}

/// A change to one rule's JSON value.
type Edit = Box<dyn FnOnce(&mut Value)>;

#[test]
fn an_alert_without_a_severity_or_summary_fails() {
    let cases: Vec<Edit> = vec![
        Box::new(|r| {
            r["labels"].as_object_mut().unwrap().remove("severity");
        }),
        Box::new(|r| {
            r.as_object_mut().unwrap().remove("labels");
        }),
        Box::new(|r| r["labels"]["severity"] = Value::String("P4".into())),
        Box::new(|r| r["labels"]["severity"] = Value::String("p2".into())),
        Box::new(|r| r["annotations"]["summary"] = Value::String(" ".into())),
        Box::new(|r| {
            r["annotations"].as_object_mut().unwrap().remove("action");
        }),
        Box::new(|r| {
            r.as_object_mut().unwrap().remove("annotations");
        }),
        Box::new(|r| r["record"] = Value::String("parked_fills_high".into())),
        Box::new(|r| {
            r.as_object_mut().unwrap().remove("expr");
        }),
    ];
    for f in cases {
        plant_rule(OMS, UNPINNED, f, &["R5"]);
    }
    // A log alert is held to the same rule.
    plant_log_rule(
        |r| {
            r["labels"].as_object_mut().unwrap().remove("severity");
        },
        &["R5"],
    );
}

#[test]
fn a_group_name_of_quant_data_platform_is_refused() {
    let mut t = Tree::real();
    edit(&mut t, OMS, |v| {
        let mut extra = v["groups"][0].clone();
        extra["name"] = serde_json::json!("lake");
        extra["rules"] = serde_json::json!([]);
        v["groups"].as_array_mut().unwrap().push(extra);
    });
    let f = crate::check(&t);
    assert_rules(&f, &["R5"]);
    assert!(f[0].text.contains("quant-data-platform"), "{f:?}");
}

#[test]
fn exactly_one_watchdog_exists() {
    let mut t = Tree::real();
    edit(&mut t, SYSTEM, |v| {
        v["groups"][0]["rules"].as_array_mut().unwrap().clear();
    });
    let f = crate::check(&t);
    assert_rules(&f, &["R5"]);
    assert!(f[0].text.contains("found 0"), "{f:?}");
    // A second one, in another file.
    let mut t = Tree::real();
    let watchdog = rule_mut(
        &mut serde_json::from_str(&t.files[SYSTEM]).unwrap(),
        WATCHDOG,
    )
    .clone();
    edit(&mut t, WATCHER, |v| {
        v["groups"][0]["rules"]
            .as_array_mut()
            .unwrap()
            .push(watchdog);
    });
    // The copy is also outside the Watchdog's group.
    let f = crate::check(&t);
    assert_rules(&f, &["R5"]);
    assert!(f.iter().any(|x| x.text.contains("found 2")), "{f:?}");
    plant_rule(
        SYSTEM,
        WATCHDOG,
        |r| r["expr"] = Value::String("vector(0)".into()),
        &["R5"],
    );
    plant_rule(
        SYSTEM,
        WATCHDOG,
        |r| r["labels"]["severity"] = Value::String("P1".into()),
        &["R5"],
    );
}

#[test]
fn log_rules_are_vlogs_and_metric_rules_are_not() {
    assert_rules(&crate::check(&with_log_rules()), &[]);
    let mut t = with_log_rules();
    edit(&mut t, LOGS, |v| {
        v["groups"][0].as_object_mut().unwrap().remove("type");
    });
    assert_rules(&crate::check(&t), &["R8"]);
    for kind in ["vlogs", "prometheus"] {
        let mut t = Tree::real();
        edit(&mut t, SYSTEM, |v| {
            v["groups"][0]["type"] = Value::String(kind.into());
        });
        assert_rules(&crate::check(&t), &["R8"]);
    }
    // A file in a subdirectory is not read by vmalert's `*.json` and not
    // by the check.
    let mut t = Tree::real();
    t.set(&format!("{METRICS_DIR}old/x.json"), "{\"groups\": 1}");
    assert!(crate::check(&t).iter().all(|x| x.rule != "R5"));
}

/// Copies the real rule `name` for the account `a` of the same venue, into
/// the group that holds it.
fn copy_for(t: &mut Tree, name: &str, a: &str) {
    let file = match name {
        n if n.starts_with("Watcher") => WATCHER,
        _ => OMS,
    };
    edit(t, file, |doc| {
        let rules = doc["groups"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .map(|g| g["rules"].as_array_mut().unwrap())
            .find(|rs| rs.iter().any(|r| r["alert"] == name))
            .unwrap_or_else(|| panic!("no rule {name}"));
        let mut r = rules.iter().find(|r| r["alert"] == name).unwrap().clone();
        let e = r["expr"]
            .as_str()
            .unwrap()
            .replace("\"main\"", &format!("\"{a}\""));
        r["expr"] = Value::String(e);
        r["labels"]["account"] = Value::String(a.into());
        rules.push(r);
    });
}

const ONE_ACCOUNT: &str = "trading = [{ venue = \"bybit-testnet\", account = \"main\" }]";

/// The real tree with a second trading account at the same venue.
fn with_second_account() -> Tree {
    let mut t = Tree::real();
    t.replace(VENUES, ONE_ACCOUNT, "trading = [{ venue = \"bybit-testnet\", account = \"main\" }, { venue = \"bybit-testnet\", account = \"b\" }]");
    t
}

#[test]
fn every_trading_account_has_its_liveness_rules() {
    const LIVENESS: [&str; 4] = [
        "JournalDiskGaugeMissing",
        "OmsDown",
        "ProjectorDown",
        "WatcherDown",
    ];
    let f = crate::check(&with_second_account());
    assert_rules(&f, &["R6"]);
    for name in LIVENESS {
        let want = format!("bybit-testnet b needs exactly one {name}");
        assert!(f.iter().any(|x| x.text.contains(&want)), "{name}: {f:?}");
    }
    // OmsDown alone is not enough: the journal gauge, the projector and
    // the watcher.
    let mut t = with_second_account();
    copy_for(&mut t, "OmsDown", "b");
    let f = crate::check(&t);
    assert_rules(&f, &["R6"]);
    assert_eq!(f.len(), 3, "{f:?}");
    // Without WatcherDown: a dead watcher of that account (no W5 kill, no
    // reconciliation) pages nobody.
    let mut t = with_second_account();
    for name in &LIVENESS[..3] {
        copy_for(&mut t, name, "b");
    }
    let f = crate::check(&t);
    assert_rules(&f, &["R6"]);
    assert!(f.len() == 1 && f[0].text.contains("bybit-testnet b needs exactly one WatcherDown"), "{f:?}");
    let mut t = with_second_account();
    for name in LIVENESS {
        copy_for(&mut t, name, "b");
    }
    assert_rules(&crate::check(&t), &[]);
    // A trading venue the watcher does not label; the real rules are then
    // for a venue the list does not hold.
    let mut t = Tree::real();
    t.replace(VENUES, ONE_ACCOUNT, "trading = [{ venue = \"okx\", account = \"main\" }]");
    let f = crate::check(&t);
    assert_rules(&f, &["R6", "R13"]);
    assert!(
        f.iter()
            .any(|x| x.rule == "R13" && x.text.contains("=> \"okx\",")),
        "{f:?}"
    );
    // No trading list, or an empty one.
    for to in ["", "trading = []", "trading = [\"bybit\"]", "trading = [{ venue = \"bybit\" }]"] {
        let mut t = Tree::real();
        t.replace(VENUES, ONE_ACCOUNT, to);
        assert_rules(&crate::check(&t), &["R13"]);
    }
    // The window, the severity and a for.
    for (name, e) in [
        (
            "OmsDown",
            "max by (venue, account) (max_over_time(oms_up{venue=\"bybit-testnet\",account=\"main\"}[5m])) == 0",
        ),
        (
            "OmsDown",
            "max by (venue, account) (oms_up{venue=\"bybit-testnet\",account=\"main\"}) == 0",
        ),
        (
            "ProjectorDown",
            "absent_over_time(projector_caught_up{venue=\"bybit-testnet\",account=\"main\"}[1h])",
        ),
        (
            "JournalDiskGaugeMissing",
            "absent_over_time(journal_disk_free_bytes{venue=\"bybit-testnet\",account=\"main\"}[1h])",
        ),
    ] {
        set_expr(OMS, name, e, &["R6"]);
    }
    for e in [
        "absent_over_time(watcher_up{venue=\"bybit-testnet\",account=\"main\"}[10m])",
        "max by (venue, account) (watcher_up{venue=\"bybit-testnet\",account=\"main\"}) == 0",
    ] {
        set_expr(WATCHER, "WatcherDown", e, &["R6"]);
    }
    plant_rule(
        WATCHER,
        "WatcherDown",
        |r| r["labels"]["severity"] = Value::String("P2".into()),
        &["R6"],
    );
    plant_rule(
        OMS,
        "OmsDown",
        |r| r["labels"]["severity"] = Value::String("P2".into()),
        &["R6"],
    );
    plant_rule(
        OMS,
        "ProjectorDown",
        |r| r["for"] = Value::String("10m".into()),
        &["R6"],
    );
    // A rule for a venue that the trading list does not hold.
    let mut t = Tree::real();
    copy_for(&mut t, "OmsDown", "b");
    let f = crate::check(&t);
    assert_rules(&f, &["R6"]);
    assert!(f[0].text.contains("does not list"), "{f:?}");
}

const LATCHED_EXPR: &str = "max by (venue, account, reason) (oms_holds{reason=~\"kill_latched|watcher_mismatch|venue_change|reducing|mismatch|storage_low\"}) > 0";

#[test]
fn every_hold_reason_has_an_alert_class() {
    let model = "crates/oms-core/src/model.rs";
    // A new hold variant without a class.
    let mut t = Tree::real();
    t.replace(
        model,
        "orders are cancelled.\n    Unmonitored,\n}",
        "orders are cancelled.\n    Unmonitored,\n    /// A new hold.\n    MarginCall(InstrumentId),\n}",
    );
    let f = crate::check(&t);
    assert_rules(&f, &["R12"]);
    assert!(f[0].text.contains("margin_call is in 0"), "{f:?}");
    // A variant renamed: the new name has no class, the old one is no reason.
    let mut t = Tree::real();
    t.replace(model, "    KillLatched,\n", "    KillSwitch,\n");
    let f = crate::check(&t);
    assert_rules(&f, &["R12"]);
    assert_eq!(f.len(), 2, "{f:?}");
    // The enum is not found.
    let mut t = Tree::real();
    t.replace(model, "pub enum HoldReason {", "pub enum HoldCause {");
    assert_rules(&crate::check(&t), &["R12"]);
    // A reason in two classes: a passing hold that pages at once.
    set_expr(
        OMS,
        "OmsHoldLatched",
        &LATCHED_EXPR.replace("storage_low", "storage_low|link_down"),
        &["R12"],
    );
    // A latched reason left out: a kill latch that pages nobody.
    set_expr(
        OMS,
        "OmsHoldLatched",
        &LATCHED_EXPR.replace("kill_latched|", ""),
        &["R12"],
    );
    // unmonitored back in the latched class: P1 at every normal start.
    let mut t = Tree::real();
    edit(&mut t, OMS, |v| {
        rule_mut(v, "OmsHoldLatched")["expr"] =
            Value::String(LATCHED_EXPR.replace("storage_low", "storage_low|unmonitored"));
        let rules = v["groups"][1]["rules"].as_array_mut().unwrap();
        rules.retain(|r| r["alert"] != "OmsUnmonitored");
    });
    let f = crate::check(&t);
    assert_rules(&f, &["R12"]);
    assert_eq!(f.len(), 2, "{f:?}");
    // The oms_up gate dropped: a stopped OMS's last state pages every 30 min.
    for name in ["OmsUnmonitored", "OmsHoldLasting"] {
        plant_rule(
            OMS,
            name,
            |r| {
                let e = r["expr"].as_str().unwrap();
                let e = e.replace(OMS_UP_GATE, "");
                r["expr"] = Value::String(e);
            },
            &["R12"],
        );
        // The gate on one instant: each missed poll restarts the `for`.
        plant_rule(
            OMS,
            name,
            |r| {
                let e = r["expr"].as_str().unwrap();
                let e = e.replace(OMS_UP_GATE, " and on(venue, account) max by (venue, account) (oms_up) == 1");
                r["expr"] = Value::String(e);
            },
            &["R12"],
        );
    }
    // The gate on a latched class: a latch of a stopped OMS goes quiet.
    set_expr(
        OMS,
        "OmsHoldLatched",
        &format!("{LATCHED_EXPR}{OMS_UP_GATE}"),
        &["R12"],
    );
    // The for, the severity, another group.
    plant_rule(
        OMS,
        "OmsUnmonitored",
        |r| r["for"] = Value::String("30s".into()),
        &["R12"],
    );
    plant_rule(
        OMS,
        "OmsOperatorHalt",
        |r| r["labels"]["severity"] = Value::String("P1".into()),
        &["R12"],
    );
    let mut t = Tree::real();
    edit(&mut t, OMS, |v| {
        let rules = v["groups"][1]["rules"].as_array_mut().unwrap();
        let i = rules
            .iter()
            .position(|r| r["alert"] == "OmsHoldLasting")
            .unwrap();
        let r = rules.remove(i);
        v["groups"][2]["rules"].as_array_mut().unwrap().push(r);
    });
    assert_rules(&crate::check(&t), &["R12"]);
    // The class table itself: a reason in two classes, or in none.
    let reasons = hold_reasons(&Tree::real().files[model]).unwrap();
    assert!(partition(&reasons, HOLD_ALERTS).is_empty());
    let mut two = HOLD_ALERTS.to_vec();
    two[1].1 = &["unmonitored", "link_down"];
    let f = partition(&reasons, &two);
    assert!(f.len() == 1 && f[0].contains("link_down is in 2"), "{f:?}");
    two[1].1 = &[];
    let f = partition(&reasons, &two);
    assert!(f.len() == 1 && f[0].contains("unmonitored is in 0"), "{f:?}");
    // A strategy-only reason in a class: the projector never pushes it, so
    // that alert term can never fire.
    let mut strategy = HOLD_ALERTS.to_vec();
    strategy[2].1 = &[
        "link_down",
        "resync",
        "in_doubt",
        "no_config",
        "venue_setting",
        "account_mode",
        "strategy_link",
    ];
    let f = partition(&reasons, &strategy);
    assert!(f.len() == 1 && f[0].starts_with("strategy_link is in a hold"), "{f:?}");
}

#[test]
fn the_design_journal_and_key_rules_are_present() {
    set_expr(
        OMS,
        "JournalDiskDaysLeftLow",
        "journal_disk_days_left < 8 and on(venue, account) (time() - tfirst_over_time(journal_disk_free_bytes[24h])) > 43200",
        &["R7"],
    );
    // Without the warm-up: the first day of a new journal pages.
    set_expr(
        OMS,
        "JournalDiskDaysLeftCritical",
        "journal_disk_days_left < 2",
        &["R7"],
    );
    set_expr(
        OMS,
        "journal_disk_days_left",
        "journal_disk_free_bytes / clamp_min(-deriv(journal_disk_free_bytes[1h]) * 86400, 1)",
        &["R7"],
    );
    for (name, f) in [
        ("JournalDiskDaysLeftLow", "for"),
        ("JournalDiskDaysLeftCritical", "severity"),
    ] {
        plant_rule(
            OMS,
            name,
            |r| {
                if f == "for" {
                    r.as_object_mut().unwrap().remove("for");
                } else {
                    r["labels"]["severity"] = Value::String("P2".into());
                }
            },
            &["R7"],
        );
    }
    // The key's days left: the design's 14 days (R5 SHOULD 4).
    set_expr(
        WATCHER,
        "WatcherApiKeyExpiring",
        "min by (venue, account) (watcher_api_key_days_left) < 7",
        &["R7"],
    );
    plant_rule(
        WATCHER,
        "WatcherApiKeyExpiring",
        |r| r["for"] = Value::String("1h".into()),
        &["R7"],
    );
    // The watcher's P1 alerts: a kill, a halt owed, a mismatch, a rejected
    // key each page at once.
    for name in [
        "WatcherMismatchActive",
        "WatcherKillActive",
        "WatcherKillHaltOwed",
        "WatcherAuthRejected",
    ] {
        plant_rule(
            WATCHER,
            name,
            |r| r["labels"]["severity"] = Value::String("P2".into()),
            &["R7"],
        );
        plant_rule(WATCHER, name, |r| r["for"] = Value::String("5m".into()), &["R7"]);
        let mut t = Tree::real();
        edit(&mut t, WATCHER, |v| {
            v["groups"][0]["rules"]
                .as_array_mut()
                .unwrap()
                .retain(|r| r["alert"] != name);
        });
        assert_rules(&crate::check(&t), &["R7"]);
    }
    set_expr(
        WATCHER,
        "WatcherKillHaltOwed",
        "max by (venue, account) (watcher_kill_halt_owed) > 1",
        &["R7"],
    );
    // The watcher's P2 alerts: a softer severity routes to `null`, a longer
    // `for` or a looser threshold pages late or never, a removed alert pages
    // nothing. The three that `OmsDown` holds back are also R10's names.
    for (name, held) in [
        ("WatcherPublicIpNotOk", false),
        ("WatcherCheckStale", true),
        ("WatcherHeartbeatStale", true),
        ("WatcherW5Unarmed", true),
        ("WatcherJournalError", false),
        ("WatcherAlertsFailing", false),
        ("WatcherAlertsDropped", false),
    ] {
        plant_rule(
            WATCHER,
            name,
            |r| r["labels"]["severity"] = Value::String("P3".into()),
            &["R7"],
        );
        plant_rule(WATCHER, name, |r| r["for"] = Value::String("5h".into()), &["R7"]);
        let mut t = Tree::real();
        edit(&mut t, WATCHER, |v| {
            v["groups"][0]["rules"]
                .as_array_mut()
                .unwrap()
                .retain(|r| r["alert"] != name);
        });
        assert_rules(&crate::check(&t), if held { &["R7", "R10"] } else { &["R7"] });
    }
    for (name, expr) in [
        ("WatcherPublicIpNotOk", "max by (venue, account) (watcher_public_ip_ok) == 0"),
        ("WatcherCheckStale", "max by (venue, account, check) (watcher_check_age_s) > 3000"),
        ("WatcherHeartbeatStale", "time() - max by (venue, account) (watcher_heartbeat_ok_ts) > 300"),
        ("WatcherW5Unarmed", "max by (venue, account) (watcher_w5_armed) == 2 and on(venue, account) max by (venue, account) (watcher_kill_active) == 0"),
        // Without the kill gate: fires during every kill.
        ("WatcherW5Unarmed", "max by (venue, account) (watcher_w5_armed) == 0"),
        ("WatcherJournalError", "max by (venue, account) (watcher_journal_error) > 1"),
        ("WatcherAlertsFailing", "max by (venue, account) (increase(watcher_alert_failures_total[1m])) > 0"),
        // The raw counter: fires for ever after the first failure.
        ("WatcherAlertsDropped", "max by (venue, account) (watcher_alerts_dropped_total) > 0"),
    ] {
        set_expr(WATCHER, name, expr, &["R7"]);
    }
    for name in ["WatcherPublicIpNotOk", "WatcherCheckStale", "WatcherHeartbeatStale", "WatcherW5Unarmed"] {
        plant_rule(
            WATCHER,
            name,
            |r| {
                r.as_object_mut().unwrap().remove("for");
            },
            &["R7"],
        );
    }
    // Moved to another group.
    let mut t = Tree::real();
    edit(&mut t, OMS, |v| {
        let rules = v["groups"][1]["rules"].as_array_mut().unwrap();
        let i = rules
            .iter()
            .position(|r| r["alert"] == "JournalDiskDaysLeftLow")
            .unwrap();
        let r = rules.remove(i);
        v["groups"][2]["rules"].as_array_mut().unwrap().push(r);
    });
    assert_rules(&crate::check(&t), &["R7"]);
    // The recording group evaluated every hour; the OMS group every minute.
    for (file, group, interval) in [
        (OMS, "journal-recording", "1h"),
        (OMS, "oms", "1m"),
        (OMS, "projector", "5m"),
        (WATCHER, "watcher", "1m"),
    ] {
        let mut t = Tree::real();
        edit(&mut t, file, |v| {
            let g = v["groups"]
                .as_array_mut()
                .unwrap()
                .iter_mut()
                .find(|g| g["name"] == group)
                .unwrap();
            g["interval"] = Value::String(interval.into());
        });
        assert_rules(&crate::check(&t), &["R7"]);
    }
}

#[test]
fn the_host_memory_and_swap_alerts_are_pinned() {
    // The comparison flipped or the threshold moved: fires on a healthy PC,
    // or late. vmalert-tool is not in CI, so R7 is what catches it.
    for (name, expr) in [
        ("HostMemoryLow", "host_memory_available_bytes > 0.1 * host_memory_total_bytes"),
        ("HostMemoryLow", "host_memory_available_bytes < 0.05 * host_memory_total_bytes"),
        ("HostSwapHigh", "host_swap_total_bytes - host_swap_free_bytes < 0.8 * host_swap_total_bytes"),
        ("HostSwapHigh", "host_swap_total_bytes - host_swap_free_bytes > 0.95 * host_swap_total_bytes"),
    ] {
        set_expr(SYSTEM, name, expr, &["R7"]);
    }
    for name in ["HostMemoryLow", "HostSwapHigh"] {
        plant_rule(SYSTEM, name, |r| r["for"] = Value::String("5h".into()), &["R7"]);
        plant_rule(
            SYSTEM,
            name,
            |r| {
                r.as_object_mut().unwrap().remove("for");
            },
            &["R7"],
        );
        let mut t = Tree::real();
        edit(&mut t, SYSTEM, |v| {
            for g in v["groups"].as_array_mut().unwrap() {
                g["rules"].as_array_mut().unwrap().retain(|r| r["alert"] != name);
            }
        });
        assert_rules(&crate::check(&t), &["R7"]);
    }
    // HostMemoryLow as P3 routes to `null`: no Telegram.
    plant_rule(
        SYSTEM,
        "HostMemoryLow",
        |r| r["labels"]["severity"] = Value::String("P3".into()),
        &["R7"],
    );
    plant_rule(
        SYSTEM,
        "HostSwapHigh",
        |r| r["labels"]["severity"] = Value::String("P1".into()),
        &["R7"],
    );
    // Their group evaluated every hour.
    let mut t = Tree::real();
    edit(&mut t, SYSTEM, |v| {
        let g = v["groups"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|g| g["name"] == "system")
            .unwrap();
        g["interval"] = Value::String("1h".into());
    });
    assert_rules(&crate::check(&t), &["R7"]);
}

#[test]
fn the_missed_evaluation_alert_is_one_alert() {
    const NAME: &str = "VmalertIterationMissed";
    // One alert per rule group, per vmalert, or without a missed group.
    for e in [
        "increase(vmalert_iteration_missed_total[10m]) > 0",
        "count by (group) (increase(vmalert_iteration_missed_total[10m]) > 0)",
        "count by (job) (increase(vmalert_iteration_missed_total[10m]) > 0)",
        "count(increase(vmalert_iteration_missed_total[10m]))",
    ] {
        set_expr(SYSTEM, NAME, e, &["R7"]);
    }
    plant_rule(SYSTEM, NAME, |r| r["for"] = Value::String("5m".into()), &["R7"]);
    plant_rule(
        SYSTEM,
        NAME,
        |r| r["labels"]["severity"] = Value::String("P3".into()),
        &["R7"],
    );
}

#[test]
fn the_missed_evaluation_alert_says_why_the_pc_stalled() {
    // What the cause line reads (ADR-049); vmalert-tool, which renders it,
    // is not in CI.
    let t = Tree::real();
    let mut v: Value = serde_json::from_str(&t.files[SYSTEM]).unwrap();
    let detail = rule_mut(&mut v, "VmalertIterationMissed")["annotations"]["detail"].clone();
    let (queries, errors) = expr::template_queries(detail.as_str().unwrap());
    assert!(errors.is_empty(), "{errors:?}");
    for want in [
        "increase(host_pressure_stall_seconds_total{resource='memory',kind='full'}[10m])",
        "increase(host_pressure_stall_seconds_total{resource='io',kind='full'}[10m])",
        "increase(host_pressure_stall_seconds_total{resource='cpu',kind='some'}[10m])",
        "increase(host_oom_kills_total[10m])",
        "min_over_time(host_memory_available_bytes[20m])",
        "min_over_time(host_swap_free_bytes[20m])",
    ] {
        assert!(queries.iter().any(|q| q.contains(want)), "{want}: {queries:?}");
    }
}

#[test]
fn the_scrape_config_reads_the_stack_on_loopback() {
    for (from, to, rules) in [
        ("\"127.0.0.1:8428\"", "\"0.0.0.0:8428\"", &["U8"][..]),
        ("\"127.0.0.1:9428\"", "\"localhost:9428\"", &["U8"][..]),
        ("\"127.0.0.1:8880\"", "\"127.0.0.1:8881\"", &["R9"][..]),
        ("\"15s\"", "\"1m\"", &["R9"][..]),
        (
            "\"job_name\": \"alertmanager\"",
            "\"job_name\": \"am\"",
            &["R9"][..],
        ),
    ] {
        let mut t = Tree::real();
        t.replace(SCRAPE, from, to);
        assert_rules(&crate::check(&t), rules);
    }
    let mut t = Tree::real();
    edit(&mut t, SCRAPE, |v| {
        v["scrape_configs"].as_array_mut().unwrap().pop();
    });
    assert_rules(&crate::check(&t), &["R9"]);
    let mut t = Tree::real();
    edit(&mut t, SCRAPE, |v| {
        let c = v["scrape_configs"][0].clone();
        v["scrape_configs"].as_array_mut().unwrap().push(c);
    });
    assert_rules(&crate::check(&t), &["R9"]);
    // A rule that names a job no scrape writes.
    set_expr(
        SYSTEM,
        "ObsComponentDown",
        "up{job=~\"victorialogs|vmalert-log|alertmanager\"} == 0",
        &["R9"],
    );
    let mut t = Tree::real();
    t.remove(SCRAPE);
    let f = crate::check(&t);
    assert!(
        f.iter().any(|x| x.rule == "R9" && x.text == "missing"),
        "{f:?}"
    );
}

#[test]
fn memory_alerts_follow_the_unit_caps() {
    let mut t = Tree::real();
    t.replace(
        SYSTEM,
        "process_resident_memory_bytes{job=\\\"vmalert-metrics\\\"} > 0.9 * 209715200",
        "process_resident_memory_bytes{job=\\\"vmalert-metrics\\\"} > 0.9 * 314572800",
    );
    assert_rules(&crate::check(&t), &["R9"]);
    set_expr(
        SYSTEM,
        "ObsMemoryNearCap",
        "process_resident_memory_bytes{job=\"victoriametrics\"} > 0.9 * 1073741824",
        &["R9"],
    );
    // A cap ten times too large: the right number is a prefix of it.
    for (from, to) in [
        ("0.9 * 104857600 or", "0.9 * 1048576000 or"),
        (
            "{job=\\\"victoriametrics\\\"} > 0.9 * 1073741824",
            "{job=\\\"victoriametrics\\\"} > 0.9 * 10737418240",
        ),
        ("0.9 * 104857600 or", "0.9 * 104857600.5 or"),
    ] {
        let mut t = Tree::real();
        t.replace(SYSTEM, from, to);
        assert_rules(&crate::check(&t), &["R9"]);
    }
    // A sixth cap term is not one of the caps.
    let mut t = Tree::real();
    t.replace(
        SYSTEM,
        "0.9 * 104857600 or",
        "0.9 * 104857600 or process_resident_memory_bytes{job=\\\"alertmanager\\\"} > 0.99 * 104857600 or",
    );
    assert_rules(&crate::check(&t), &["R9"]);
    // The collector's term (ADR-047): its own cgroup limit, at 90 %, and
    // it must be there.
    for to in [
        "\"",
        " or md_collector_memory_bytes > 0.95 * md_collector_memory_max_bytes\"",
        " or md_collector_memory_bytes > 0.9 * 1073741824\"",
    ] {
        let mut t = Tree::real();
        t.replace(
            SYSTEM,
            " or md_collector_memory_bytes > 0.9 * md_collector_memory_max_bytes\"",
            to,
        );
        assert_rules(&crate::check(&t), &["R9"]);
    }
}

#[test]
fn the_pinned_rules_are_evaluated_at_the_design_interval() {
    // A group's interval changed: the P1 rules of the OMS and the watcher,
    // the Watchdog's group.
    for (file, group, interval) in [
        (OMS, "oms", "1h"),
        (OMS, "journal-recording", "10s"),
        (WATCHER, "watcher", "6h"),
        (SYSTEM, "watchdog", "1h"),
    ] {
        let mut t = Tree::real();
        edit(&mut t, file, |v| {
            let g = v["groups"]
                .as_array_mut()
                .unwrap()
                .iter_mut()
                .find(|g| g["name"] == group)
                .unwrap();
            g["interval"] = Value::String(interval.into());
        });
        assert_rules(&crate::check(&t), &["R7"]);
    }
    // A group evaluated at the default may also name it.
    let mut t = Tree::real();
    edit(&mut t, OMS, |v| {
        v["groups"][1]["interval"] = Value::String("10s".into());
    });
    assert_rules(&crate::check(&t), &[]);
    // The Watchdog with a for, or in a group of its own.
    plant_rule(
        SYSTEM,
        WATCHDOG,
        |r| r["for"] = Value::String("1h".into()),
        &["R5"],
    );
    let mut t = Tree::real();
    edit(&mut t, SYSTEM, |v| {
        let r = v["groups"][0]["rules"].as_array_mut().unwrap().remove(0);
        v["groups"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!({"name": "late", "interval": "1h", "rules": [r]}));
    });
    assert_rules(&crate::check(&t), &["R5"]);
    // A per-venue rule in a group of its own.
    let mut t = Tree::real();
    edit(&mut t, WATCHER, |v| {
        let rules = v["groups"][0]["rules"].as_array_mut().unwrap();
        let i = rules.iter().position(|r| r["alert"] == "WatcherDown").unwrap();
        let r = rules.remove(i);
        v["groups"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!({"name": "late", "interval": "1h", "rules": [r]}));
    });
    assert_rules(&crate::check(&t), &["R6"]);
}
