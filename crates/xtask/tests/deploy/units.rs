//! Unit rules: memory caps, timers, the collector's restart and protection
//! settings, the trading slice, schedules, the daily-job lock, listeners,
//! storage paths, store and vmalert flags, venues, the install map, service
//! identity, the audit's checkout, state and lake writes, the text of command
//! lines, the stack units' restart and sandbox settings, and the bounds of
//! the seal, archiver and audit runs (ADR-035); the OMS units: the OMS
//! started by a person only, the watcher's restart, their identities and the
//! stop permission, the journal mount and state directories, their sandbox
//! (ADR-036); the handlers of a daily job's end (ADR-043); the archiver's
//! content metrics (ADR-046).

use std::collections::BTreeSet;

use crate::tree::{Finding, Parsed, Tree, Unit, file_name, finding};

const OBS: &str = "deploy/observability/";

/// Units that the kernel must keep alive under memory pressure (U3,
/// protected group).
pub const PROTECTED: &[&str] = &[
    "md-collector@.service",
    "oms-node.service",
    "watcher.service",
];

/// The observability stack's own services (U15: they run as `hlobs`) and
/// the one directory each may write (U18).
const STACK: &[(&str, Want)] = &[
    (
        "victoriametrics.service",
        Is("/mnt/nvme/observability/victoria-metrics"),
    ),
    (
        "victorialogs.service",
        Is("/mnt/nvme/observability/victoria-logs"),
    ),
    ("vmalert-metrics.service", Absent),
    ("vmalert-logs.service", Absent),
    (
        "alertmanager.service",
        Is("/mnt/nvme/observability/alertmanager"),
    ),
    ("grafana.service", Is("/mnt/nvme/observability/grafana")),
    ("tg-relay.service", Absent),
];

/// U18: restarted after a failure, sandboxed, and stopped by no other unit
/// (a restart of a store must not stop vmalert).
const STACK_SETTINGS: &[(&str, &str, Want)] = &[
    ("Service", "Restart", Is("on-failure")),
    ("Service", "RestartSec", Is("5")),
    ("Service", "NoNewPrivileges", Is("yes")),
    ("Service", "ProtectSystem", Is("strict")),
    ("Service", "ProtectHome", Is("yes")),
    ("Service", "PrivateTmp", Is("yes")),
    ("Unit", "Requires", Absent),
    ("Unit", "Requisite", Absent),
    ("Unit", "BindsTo", Absent),
    ("Unit", "PartOf", Absent),
];

/// Store path flags (U9) and the units that must give theirs once.
const STORE_FLAGS: &[&str] = &["storageDataPath", "storage.path", "lake"];
const STORES: &[(&str, &str)] = &[
    ("victoriametrics.service", "storageDataPath"),
    ("victorialogs.service", "storageDataPath"),
    ("alertmanager.service", "storage.path"),
    ("md-lake-seal@.service", "lake"),
    ("md-archiver@.service", "lake"),
];

/// Oneshot runs that hold the daily lock or the next hour's seal while they
/// run: each ends after at most this time (U19).
const BOUNDED: &[&str] = &[
    "md-lake-seal@.service",
    "md-archiver@.service",
    "crypto-lake-audit@.service",
    "oms-export.service",
];
const RUN_TIMEOUT: &str = "6h";

/// The `MemoryMax` of each unit (U6, design §8.5).
pub const MEMORY_MAX: &[(&str, &str)] = &[
    ("victoriametrics.service", "1G"),
    ("victorialogs.service", "1G"),
    ("vmalert-metrics.service", "200M"),
    ("vmalert-logs.service", "200M"),
    ("alertmanager.service", "100M"),
    ("grafana.service", "512M"),
    ("tg-relay.service", "50M"),
    ("daily-job-alert@.service", "32M"),
    ("daily-job-resolve@.service", "32M"),
    ("md-collector@.service", "1G"),
    ("md-lake-seal@.service", "1G"),
    ("md-archiver@.service", "4G"),
    ("crypto-lake-audit@.service", "4G"),
    ("oms-node.service", "512M"),
    ("watcher.service", "100M"),
    ("oms-projector.service", "100M"),
    ("oms-export.service", "4G"),
];

/// Timers and their `OnCalendar` (U5).
const TIMERS: &[(&str, &str)] = &[
    ("md-lake-seal@.timer", "*-*-* *:05:00 UTC"),
    ("md-archiver@.timer", "*-*-* 01:10:00 UTC"),
    ("crypto-lake-audit@.timer", "*-*-* 02:30:00 UTC"),
    ("oms-export.timer", "*-*-* 03:30:00 UTC"),
];

/// Daily jobs, which run one at a time under one lock (U7).
const DAILY: &[&str] = &[
    "md-archiver@.service",
    "crypto-lake-audit@.service",
    "oms-export.service",
];
/// Makes the lock file as root (`+`) before the job takes it: a file of
/// `hllake` there would be closed to `oms-export`, which runs as root.
const LOCK_FILE: &str = "+/usr/bin/touch /run/lock/hl-oms-daily.lock";
const LOCK: &str = "/usr/bin/flock /run/lock/hl-oms-daily.lock ";

/// The audit unit, its script, and the directories that verify and the
/// auditor write inside the read-only lake (U12, U16).
const AUDIT: &str = "crypto-lake-audit@.service";
const AUDIT_SCRIPT: &str = "crypto-lake-audit.sh";
const L0: &str = "/mnt/nvme/lake/crypto/l0";
const VERIFY_DIR: &str = "/mnt/nvme/lake/crypto/l0/_verify";
const AUDIT_DIR: &str = "/mnt/nvme/lake/crypto/audit";
/// The KR pipeline's checkouts (with `-official` and any other suffix).
const KR_CHECKOUT: &str = "/mnt/nvme/gitproject/quant-data-platform";
/// The auditor's state file in the script: the unit's state directory.
const AUDIT_STATE: &str = "--state \"$STATE_DIRECTORY/audit-$venue.json\"";
/// The value check's state file, beside it.
const VALUES_STATE: &str = "--state \"$STATE_DIRECTORY/values-$venue.json\"";
/// The state file of the SLIs, beside them.
const SLI_STATE: &str = "--state \"$STATE_DIRECTORY/sli-$venue.json\"";
/// The auditor pushes to the local VictoriaMetrics only.
const AUDIT_VM_URL: &str = "--vm-url http://127.0.0.1:8428";
/// The script lines that decide which dates are verified again and what the
/// unit's status says (D4), each once. The script has no test of its own in
/// CI (D11 runs it by hand), so its text is pinned (U12).
const AUDIT_SCRIPT_LINES: &[&str] = &[
    "while [ \"$i\" -le 9 ]; do",
    "future=$(find \"$stamp\" -newermt \"@$now\" -print) || future=1",
    "if ! changed=$(sealed \"$d\" -cnewer \"$stamp\"); then",
    "rm -f \"$stamp.new\"",
    "exit 5",
    // The value check: public files over HTTPS only, its result in
    // the exit status.
    "if mkdir \"$files\" && wanted=$(values --wanted); then",
    "curl -fsS --proto =https --retry 3 --max-time 900 -o \"$file.part\" \"$url\" && mv \"$file.part\" \"$file\"",
    "values --files \"$files\" || values_failed=1",
    "[ \"$status\" -eq 0 ] || exit \"$status\"",
    "exit 6",
    // The SLIs come after the value check, whose result they read.
    "\"$UV\" run --no-sync python -m quant_data.crypto sli --lake \"$LAKE\" --venue \"$venue\" --state \"$STATE_DIRECTORY/sli-$venue.json\" --values-state \"$STATE_DIRECTORY/values-$venue.json\" --vm-url http://127.0.0.1:8428 || sli_failed=1",
    "exit 7",
    // The two DAG tasks' results, to the loopback only.
    "\"$MD_LAKE\" task --venue \"$venue\" --vm 127.0.0.1:8428 --task \"$1\" --result \"$2\" --value \"$3\" --seconds \"$(($(date -u +%s) - $4))\" ||",
    "damaged=$([ -z \"$results\" ] || grep -lE '\"framing_errors\":[1-9]|\"error\":\"' $results)",
    "if [ -n \"$verify_failed\" ] || [ -n \"$damaged\" ]; then",
    "task verify_raw fail 0 \"$now\"",
    "task verify_raw ok \"$verified\" \"$now\"",
    "task audit_tables ok 0 \"$audit_start\"",
];
/// The stamp is taken, then a second passes, then verify lists the files,
/// then the stamp is kept: these lines once each, in this order.
const AUDIT_STAMP_ORDER: &[&str] = &[
    "if ! touch \"$stamp.new\"; then",
    "sleep 1",
    "if \"$MD_LAKE\" verify --venue \"$venue\" --lake \"$LAKE\" --date \"$d\" --json >/dev/null; then",
    "if ! mv -f \"$stamp.new\" \"$stamp\"; then",
];
/// The lake the audit unit's path lines name; the script works in `$LAKE`.
const AUDIT_LAKE: &str = "/mnt/nvme/lake";
/// The audit unit's two path lines, exactly.
const AUDIT_PATHS: &[(&str, &str, Want)] = &[
    (
        "Service",
        "ReadOnlyPaths",
        Is("/mnt/nvme/lake/crypto/l0 /mnt/nvme/lake/crypto/l1"),
    ),
    (
        "Service",
        "ReadWritePaths",
        Is("/mnt/nvme/lake/crypto/l0/_verify /mnt/nvme/lake/crypto/audit"),
    ),
];

/// The OMS unit (U20): started by a person only.
const OMS: &str = "oms-node.service";
/// U20: keys that would bring a stopped OMS back, in any section.
const OMS_NO_RESTART: &[&str] = &[
    "RestartSec",
    "RestartPreventExitStatus",
    "RestartForceExitStatus",
    "RestartSteps",
    "RestartMaxDelaySec",
    "OnFailure",
    "OnSuccess",
    "Upholds",
    "WatchdogSec",
];
/// U20: units that start the service of their own name without naming it.
const OMS_ACTIVATORS: &[&str] = &["oms-node.timer", "oms-node.socket", "oms-node.path"];
/// U20, U21: the one command of each unit. A shell loop around the binary,
/// or an `ExecStopPost=` that starts it, brings a stopped process back.
const OMS_EXEC: &str = "/usr/local/bin/oms-node run --config /etc/hl-oms/oms-node.toml";
const WATCHER_EXEC: &str = "/usr/local/bin/watcher --config /etc/hl-oms/watcher.toml";

/// The watcher unit (U21): back after a crash, never stopped with the OMS.
const WATCHER: &str = "watcher.service";
const WATCHER_SETTINGS: &[(&str, &str, Want)] = &[
    ("Service", "Restart", Is("on-failure")),
    ("Service", "RestartSec", Is("5")),
    ("Service", "RestartPreventExitStatus", Is("2")),
    ("Install", "WantedBy", Is("multi-user.target")),
];
/// U21: keys that would stop, or keep from starting, the watcher with
/// another unit, in any section.
const NO_FOLLOW: &[&str] = &[
    "Requires",
    "Requisite",
    "BindsTo",
    "PartOf",
    "Upholds",
    "Conflicts",
    "PropagatesStopTo",
    "StopPropagatedFrom",
    "JoinsNamespaceOf",
];
/// U21: keys that change the pinned restart policy, in any section: a start
/// limit the watcher can reach, or a crash counted as a clean exit, leaves it
/// down for good.
const WATCHER_NO_GIVE_UP: &[&str] = &[
    "StartLimitIntervalSec",
    "StartLimitInterval",
    "StartLimitBurst",
    "SuccessExitStatus",
    "RestartForceExitStatus",
];

/// U22: the OMS's user and group; the watcher must have the same ones.
const OMS_USER: &str = "hloms";
const LAKE_USER: &str = "hllake";
const LAKE_WRITERS: [&str; 4] = [
    "md-collector@.service",
    "md-lake-seal@.service",
    ARCHIVER,
    AUDIT,
];
const PROJECTOR: &str = "oms-projector.service";
const EXPORT: &str = "oms-export.service";
/// U22: the one polkit rule and its text, compared line by line without the
/// whitespace inside lines: the watcher's user may stop the OMS unit and
/// nothing else (ADR-036).
const POLKIT_DIR: &str = "deploy/observability/polkit/";
const POLKIT_DST: &str = "/etc/polkit-1/rules.d/";
const POLKIT_RULE: &str = r#"// The watcher (user hloms) may stop the OMS unit and nothing else (ADR-036).
polkit.addRule(function(action, subject) {
    if (action.id == "org.freedesktop.systemd1.manage-units" &&
        subject.user == "hloms" &&
        action.lookup("unit") == "oms-node.service" &&
        action.lookup("verb") == "stop") {
        return polkit.Result.YES;
    }
});
"#;

/// U23: the journal's own file system and its data directory. Without the
/// mount the path is a plain directory on the lake's file system: an OMS
/// started there would begin a new, empty journal.
const JOURNAL_FS: &str = "/mnt/nvme/hl-oms-journal";
const JOURNAL_DATA: &str = "/mnt/nvme/hl-oms-journal/data";
const JOURNAL_READERS: &[&str] = &[WATCHER, PROJECTOR, EXPORT];
/// U23: the export writes the trading subtree of the lake and the daily
/// lock file (flock creates it; `/run` is read-only under
/// `ProtectSystem=strict`).
const RUN_LOCK: &str = "/run/lock";
const EXPORT_WRITES: &[&str] = &["/mnt/nvme/lake/crypto/trading", RUN_LOCK];
/// U23: the kill marker's directory, `/var/lib/hl-oms` (persistent, shared by
/// the OMS and the watcher).
const MARKER_DIR: &str = "hl-oms";

/// U24: the sandbox of the four OMS units.
const OMS_SANDBOX: &[(&str, &str, Want)] = &[
    ("Service", "NoNewPrivileges", Is("yes")),
    ("Service", "ProtectSystem", Is("strict")),
    ("Service", "ProtectHome", Is("yes")),
    ("Service", "PrivateTmp", Is("yes")),
];

/// The Telegram relay (ADR-042): its unit and the one address it listens
/// on (U8). Alertmanager's `api_url` names that address (R11).
pub const RELAY: &str = "tg-relay.service";
pub const RELAY_LISTEN: &str = "127.0.0.1:18081";
/// U25 (ADR-043, ADR-045): the handlers of a daily job's end. Each job's
/// `OnFailure=` starts the alert handler and its `OnSuccess=` the resolve
/// handler, with the job unit's full name as instance; the handlers post to
/// the loopback Alertmanager, push the job metrics to the loopback
/// VictoriaMetrics, and start nothing when they fail themselves.
const JOB_ALERT: &str = "daily-job-alert@.service";
const JOB_RESOLVE: &str = "daily-job-resolve@.service";
const HANDLERS: &[&str] = &[JOB_ALERT, JOB_RESOLVE];
/// The jobs whose end the handlers report: the bounded oneshots (U19).
const ALERTED_JOBS: &[&str] = BOUNDED;
const JOB_HOOKS: &[(&str, &str)] = &[
    ("OnFailure", "daily-job-alert@%n.service"),
    ("OnSuccess", "daily-job-resolve@%n.service"),
];
/// The handler units' names in other units' text (without `.service`, as
/// systemctl finds a unit by its bare name).
const HANDLER_NAMES: &[&str] = &["daily-job-alert@", "daily-job-resolve@"];
/// Their one command line each, with the loopback addresses of
/// Alertmanager and VictoriaMetrics.
const HANDLER_EXEC: &[(&str, &str)] = &[
    (
        JOB_ALERT,
        "/usr/local/bin/daily-job-alert --alertmanager 127.0.0.1:9093 --vm 127.0.0.1:8428 fire %i",
    ),
    (
        JOB_RESOLVE,
        "/usr/local/bin/daily-job-alert --alertmanager 127.0.0.1:9093 --vm 127.0.0.1:8428 resolve %i",
    ),
];
/// U25: a bounded oneshot whose only network is loopback.
const HANDLER_SETTINGS: &[(&str, &str, Want)] = &[
    ("Service", "Type", Is("oneshot")),
    ("Service", "TimeoutStartSec", Is("90")),
    ("Service", "TimeoutSec", Absent),
    ("Service", "IPAddressDeny", Is("any")),
    ("Service", "IPAddressAllow", Is("localhost")),
];
/// U18 for the handlers: the stack units' isolation without their restart
/// (a oneshot; a failed handler stays failed).
const HANDLER_SANDBOX: &[(&str, &str, Want)] = &[
    ("Service", "NoNewPrivileges", Is("yes")),
    ("Service", "ProtectSystem", Is("strict")),
    ("Service", "ProtectHome", Is("yes")),
    ("Service", "PrivateTmp", Is("yes")),
    ("Service", "ReadWritePaths", Absent),
    ("Unit", "Requires", Absent),
    ("Unit", "Requisite", Absent),
    ("Unit", "BindsTo", Absent),
    ("Unit", "PartOf", Absent),
];

/// U26 (ADR-046): the archiver pushes its content metrics to the loopback
/// VictoriaMetrics, and that is its only network.
const ARCHIVER: &str = "md-archiver@.service";
const SEAL: &str = "md-lake-seal@.service";
const ARCHIVER_VM: &str = "127.0.0.1:8428";
const ARCHIVER_NET: &[(&str, &str, Want)] = &[
    ("Service", "IPAddressDeny", Is("any")),
    ("Service", "IPAddressAllow", Is("localhost")),
];

/// U14: where a binary of this workspace (`[[binary]]` of the install map)
/// goes, and its mode.
const BIN_DIR: &str = "/usr/local/bin/";
const BIN_MODE: &str = "0755";

/// Files under `deploy/observability/` that are not installed (U14).
const NOT_INSTALLED: &[&str] = &["install.toml", "venues.toml", "metrics.toml"];
const NOT_INSTALLED_DIRS: &[&str] = &["vmalert/tests/"];

#[derive(Clone, Copy)]
enum Want {
    Is(&'static str),
    Set,
    Absent,
}
use Want::{Absent, Is, Set};

/// U3, collector group: restarted at once, forever, unless its
/// configuration was refused.
const COLLECTOR: &[(&str, &str, Want)] = &[
    ("Service", "Type", Is("notify")),
    ("Service", "Restart", Is("always")),
    ("Service", "RestartSec", Is("2")),
    ("Service", "WatchdogSec", Is("30s")),
    ("Service", "NotifyAccess", Is("main")),
    ("Service", "RestartPreventExitStatus", Is("2")),
    ("Unit", "StartLimitIntervalSec", Is("0")),
    // The older name, and the keys in [Service] (still read there), would
    // set a limit again.
    ("Unit", "StartLimitInterval", Absent),
    ("Service", "StartLimitIntervalSec", Absent),
    ("Service", "StartLimitInterval", Absent),
    ("Service", "RestartSteps", Absent),
    ("Service", "RestartMaxDelaySec", Absent),
];

/// U3, protected group (plus `MemoryMin` = half of `MemoryMax`).
const PROTECTION: &[(&str, &str, Want)] = &[
    ("Service", "Slice", Is("trading.slice")),
    ("Service", "OOMScoreAdjust", Is("-900")),
    ("Service", "MemorySwapMax", Is("0")),
    ("Service", "MemoryMin", Set),
    ("Service", "IOWeight", Is("1000")),
    ("Service", "MemoryHigh", Absent),
];

pub fn check(t: &Tree, p: &Parsed, out: &mut Vec<Finding>) {
    u1_memory_max(p, out);
    u2_timers(p, out);
    u3_collector(p, out);
    u4_slice(p, out);
    u5_schedules(p, out);
    u6_design_caps(p, out);
    u7_daily_lock(p, out);
    u8_listeners(p, out);
    u9_stores(p, out);
    u10_u11_flags(p, out);
    u12_audit_checkout_and_state(t, p, out);
    u13_venues(t, p, out);
    u14_install_map(t, p, out);
    u15_identity(p, out);
    u16_lake_writes(p, out);
    u17_exec_text(p, out);
    u18_stack_settings(p, out);
    u19_bounded_runs(p, out);
    u20_oms_started_by_a_person(t, p, out);
    u21_watcher_restart(p, out);
    u22_identities(t, p, out);
    u23_journal_and_state(p, out);
    u24_sandbox(p, out);
    u25_job_handlers(p, out);
    u26_archiver_metrics(p, out);
}

/// A systemd size: bytes, or a number with `K`, `M` or `G` (base 1024).
pub fn size(v: &str) -> Option<u64> {
    let (n, mult) = match v.char_indices().last()? {
        (i, 'K') => (&v[..i], 1u64 << 10),
        (i, 'M') => (&v[..i], 1 << 20),
        (i, 'G') => (&v[..i], 1 << 30),
        _ => (v, 1),
    };
    if n.is_empty() || !n.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    n.parse::<u64>().ok()?.checked_mul(mult)
}

fn named<'a>(p: &'a Parsed, name: &'a str) -> impl Iterator<Item = &'a Unit> + 'a {
    p.units.iter().filter(move |u| u.name == name)
}

/// Reports a unit of `names` that does not exist; returns the units found.
fn required<'a>(
    p: &'a Parsed,
    name: &'a str,
    rule: &'static str,
    out: &mut Vec<Finding>,
) -> Vec<&'a Unit> {
    let found: Vec<&Unit> = named(p, name).collect();
    if found.is_empty() {
        finding(out, &format!("{OBS}systemd/{name}"), rule, "missing");
    }
    found
}

fn expect(
    u: &Unit,
    rule: &'static str,
    (section, key, want): (&str, &str, Want),
    out: &mut Vec<Finding>,
) {
    let got = u.ini.values(section, key);
    let ok = match want {
        Is(v) => got == [v],
        Set => got.len() == 1,
        Absent => got.is_empty(),
    };
    if !ok {
        let need = match want {
            Is(v) => format!("exactly once as {v}"),
            Set => "exactly once".to_string(),
            Absent => "absent".to_string(),
        };
        finding(
            out,
            &u.path,
            rule,
            format!("[{section}] {key} must be {need} (found {got:?})"),
        );
    }
}

/// The command lines of a unit: every `Exec*` value of `[Service]`.
fn exec_lines(u: &Unit) -> Vec<&str> {
    u.ini
        .entries
        .iter()
        .filter(|(s, k, _)| s == "Service" && k.starts_with("Exec"))
        .map(|(_, _, v)| v.as_str())
        .collect()
}

/// The words of a command or `Environment=` line as systemd splits them: at
/// whitespace, with `"…"` and `'…'` quoting.
fn words(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut word = String::new();
    let mut quote = None;
    let mut started = false;
    for c in line.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => word.push(c),
            None if c == '"' || c == '\'' => {
                quote = Some(c);
                started = true;
            }
            None if c.is_whitespace() => {
                if started {
                    out.push(std::mem::take(&mut word));
                    started = false;
                }
            }
            None => {
                word.push(c);
                started = true;
            }
        }
    }
    if started {
        out.push(word);
    }
    out
}

/// Every value of the command-line flag `name` (written without dashes), as
/// the Go, kingpin and clap parsers read it: one or two dashes, the value
/// after `=` or in the next word. A flag at the end with no value reads as
/// empty.
pub fn flag_values(u: &Unit, name: &str) -> Vec<String> {
    let mut found = Vec::new();
    for line in exec_lines(u) {
        let w = words(line);
        for (i, word) in w.iter().enumerate() {
            let Some(flag) = word.strip_prefix("--").or_else(|| word.strip_prefix('-')) else {
                continue;
            };
            match flag.split_once('=') {
                Some((n, v)) if n == name => found.push(v.to_string()),
                None if flag == name => {
                    found.push(w.get(i + 1).cloned().unwrap_or_default());
                }
                _ => {}
            }
        }
    }
    found
}

/// `NAME=value` pairs of the unit's `Environment=` lines, in order; an empty
/// `Environment=` clears the ones before it, as in systemd.
fn environment(u: &Unit) -> Vec<(String, String)> {
    let mut env = Vec::new();
    for line in u.ini.values("Service", "Environment") {
        if line.trim().is_empty() {
            env.clear();
        }
        env.extend(words(line).into_iter().filter_map(|kv| {
            kv.split_once('=')
                .map(|(k, v)| (k.to_string(), v.to_string()))
        }));
    }
    env
}

/// Every value the unit's environment gives `name`.
fn env_values<'a>(env: &'a [(String, String)], name: &str) -> Vec<&'a str> {
    env.iter()
        .filter(|(k, _)| k == name)
        .map(|(_, v)| v.as_str())
        .collect()
}

/// `v` with a leading `${NAME}` or `$NAME` replaced by the last value the
/// unit sets for it; `Err(NAME)` when the unit does not set it.
fn resolve<'a>(env: &'a [(String, String)], v: &'a str) -> Result<&'a str, &'a str> {
    match v
        .strip_prefix("${")
        .and_then(|r| r.strip_suffix('}'))
        .or_else(|| v.strip_prefix('$'))
    {
        Some(name) => env_values(env, name).last().copied().ok_or(name),
        None => Ok(v),
    }
}

fn u1_memory_max(p: &Parsed, out: &mut Vec<Finding>) {
    for u in p.units.iter().filter(|u| u.name.ends_with(".service")) {
        let v = u.ini.values("Service", "MemoryMax");
        if v.len() != 1 || size(v[0]).is_none() {
            finding(
                out,
                &u.path,
                "U1",
                format!(
                    "[Service] MemoryMax must be given once as a size, not infinity (found {v:?})"
                ),
            );
        }
    }
}

fn u2_timers(p: &Parsed, out: &mut Vec<Finding>) {
    let names: BTreeSet<&str> = p.units.iter().map(|u| u.name.as_str()).collect();
    // The handlers are started by the jobs' OnFailure=/OnSuccess= (U25).
    for u in p.units.iter().filter(|u| {
        u.ini.values("Service", "Type") == ["oneshot"] && !HANDLERS.contains(&u.name.as_str())
    }) {
        let timer = format!("{}.timer", u.name.trim_end_matches(".service"));
        if !names.contains(timer.as_str()) {
            finding(
                out,
                &u.path,
                "U2",
                format!("a oneshot service without its timer {timer}"),
            );
        }
    }
    for u in p.units.iter().filter(|u| u.name.ends_with(".timer")) {
        let service = format!("{}.service", u.name.trim_end_matches(".timer"));
        if !names.contains(service.as_str()) {
            finding(
                out,
                &u.path,
                "U2",
                format!("a timer without its service {service}"),
            );
        }
        if !u.ini.any("Unit").is_empty() {
            finding(
                out,
                &u.path,
                "U2",
                "a timer starts the service of its own name: no Unit=",
            );
        }
    }
}

fn u3_collector(p: &Parsed, out: &mut Vec<Finding>) {
    for u in required(p, "md-collector@.service", "U3", out) {
        for &row in COLLECTOR {
            expect(u, "U3", row, out);
        }
    }
    for name in PROTECTED {
        for u in required(p, name, "U3", out) {
            for &row in PROTECTION {
                expect(u, "U3", row, out);
            }
            let max = u.ini.one("Service", "MemoryMax").and_then(size);
            let min = u.ini.one("Service", "MemoryMin").and_then(size);
            if !matches!((min, max), (Some(min), Some(max)) if min.checked_mul(2) == Some(max)) {
                finding(out, &u.path, "U3", "MemoryMin must be half of MemoryMax");
            }
        }
    }
}

fn u4_slice(p: &Parsed, out: &mut Vec<Finding>) {
    let need = p
        .units
        .iter()
        .filter(|u| u.ini.values("Service", "Slice").contains(&"trading.slice"))
        .map(|u| {
            u.ini
                .one("Service", "MemoryMin")
                .and_then(size)
                .unwrap_or(0)
        })
        .sum::<u64>();
    for u in required(p, "trading.slice", "U4", out) {
        expect(u, "U4", ("Slice", "CPUWeight", Is("1000")), out);
        let have = u.ini.one("Slice", "MemoryMin").and_then(size);
        if have.is_none_or(|h| h < need) {
            finding(
                out,
                &u.path,
                "U4",
                format!(
                    "[Slice] MemoryMin must reserve at least the {need} bytes of MemoryMin of its units"
                ),
            );
        }
    }
}

fn u5_schedules(p: &Parsed, out: &mut Vec<Finding>) {
    for &(name, when) in TIMERS {
        for u in required(p, name, "U5", out) {
            expect(u, "U5", ("Timer", "OnCalendar", Is(when)), out);
            expect(u, "U5", ("Timer", "Persistent", Is("true")), out);
        }
    }
}

fn u6_design_caps(p: &Parsed, out: &mut Vec<Finding>) {
    for &(name, cap) in MEMORY_MAX {
        for u in required(p, name, "U6", out) {
            if u.ini.one("Service", "MemoryMax").and_then(size) != size(cap) {
                finding(
                    out,
                    &u.path,
                    "U6",
                    format!("MemoryMax must be the design cap {cap}"),
                );
            }
        }
    }
}

fn u7_daily_lock(p: &Parsed, out: &mut Vec<Finding>) {
    for name in DAILY {
        for u in required(p, name, "U7", out) {
            if u.ini.values("Service", "ExecStart").is_empty() {
                finding(out, &u.path, "U7", "no ExecStart");
            }
            for key in ["ExecStart", "ExecStartPre", "ExecStartPost"] {
                for v in u.ini.values("Service", key) {
                    let makes_lock_file = key == "ExecStartPre" && v == LOCK_FILE;
                    if !v.starts_with(LOCK) && !makes_lock_file {
                        finding(
                            out,
                            &u.path,
                            "U7",
                            format!("{key} must begin with {LOCK:?}"),
                        );
                    }
                }
            }
        }
    }
}

pub fn loopback_port(v: &str) -> bool {
    v.strip_prefix("127.0.0.1:")
        .is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
}

fn u8_listeners(p: &Parsed, out: &mut Vec<Finding>) {
    // Every spelling of a listener flag counts: the tools accept a repeated
    // one as a second listener (VictoriaMetrics, Alertmanager) or let the
    // last value win.
    for u in &p.units {
        for flag in ["httpListenAddr", "web.listen-address", "listen"] {
            for v in flag_values(u, flag) {
                if !loopback_port(&v) {
                    finding(
                        out,
                        &u.path,
                        "U8",
                        format!("-{flag} {v} must be 127.0.0.1:<port>"),
                    );
                }
            }
        }
    }
    // A listener without the flag binds every interface: each stack
    // listener names its address once.
    for &(name, flag) in &[
        ("victoriametrics.service", "httpListenAddr"),
        ("victorialogs.service", "httpListenAddr"),
        ("vmalert-metrics.service", "httpListenAddr"),
        ("vmalert-logs.service", "httpListenAddr"),
        ("alertmanager.service", "web.listen-address"),
    ] {
        for u in named(p, name) {
            if flag_values(u, flag).len() != 1 {
                finding(out, &u.path, "U8", format!("-{flag} must be given once"));
            }
        }
    }
    // The relay listens where Alertmanager's `api_url` sends (R11).
    for u in required(p, RELAY, "U8", out) {
        if flag_values(u, "listen") != [RELAY_LISTEN] {
            finding(
                out,
                &u.path,
                "U8",
                format!("--listen must be given once as {RELAY_LISTEN}, the address of Alertmanager's api_url"),
            );
        }
    }
    for u in named(p, "alertmanager.service") {
        if flag_values(u, "cluster.listen-address") != [""] {
            finding(
                out,
                &u.path,
                "U8",
                "--cluster.listen-address= must be given once with an empty value (no gossip port)",
            );
        }
    }
}

fn u9_stores(p: &Parsed, out: &mut Vec<Finding>) {
    for u in &p.units {
        let env = environment(u);
        let mut values: Vec<(String, String)> = Vec::new();
        for flag in STORE_FLAGS {
            values.extend(
                flag_values(u, flag)
                    .into_iter()
                    .map(|v| (format!("-{flag} "), v)),
            );
        }
        values.extend(
            env_values(&env, "LAKE")
                .into_iter()
                .map(|v| ("LAKE=".to_string(), v.to_string())),
        );
        for (what, v) in &values {
            match resolve(&env, v) {
                Err(name) => finding(
                    out,
                    &u.path,
                    "U9",
                    format!("{what}{v}: the unit does not set {name}"),
                ),
                Ok(resolved) if !resolved.starts_with("/mnt/nvme/") => finding(
                    out,
                    &u.path,
                    "U9",
                    format!("{what}{v} = {resolved} must be under /mnt/nvme/"),
                ),
                Ok(_) => {}
            }
        }
    }
    // Without the flag the tool writes to a relative default.
    for &(name, flag) in STORES {
        for u in named(p, name) {
            if flag_values(u, flag).len() != 1 {
                finding(out, &u.path, "U9", format!("-{flag} must be given once"));
            }
        }
    }
}

/// (unit, rule, flags (without dashes) with an exact value, flags that need
/// some value).
type FlagRule = (
    &'static str,
    &'static str,
    &'static [(&'static str, &'static str)],
    &'static [&'static str],
);

fn u10_u11_flags(p: &Parsed, out: &mut Vec<Finding>) {
    const FLAGS: &[FlagRule] = &[
        (
            "victoriametrics.service",
            "U10",
            &[("retentionPeriod", "1y")],
            &["memory.allowedBytes"],
        ),
        (
            "victorialogs.service",
            "U10",
            &[("retentionPeriod", "1y")],
            &[],
        ),
        (
            "vmalert-metrics.service",
            "U11",
            &[
                ("datasource.url", "http://127.0.0.1:8428"),
                ("evaluationInterval", "10s"),
            ],
            &["notifier.url", "remoteWrite.url"],
        ),
        (
            "vmalert-logs.service",
            "U11",
            &[
                ("datasource.url", "http://127.0.0.1:9428"),
                ("rule.defaultRuleType", "vlogs"),
                ("evaluationInterval", "30s"),
            ],
            &["notifier.url"],
        ),
    ];
    for &(name, rule, exact, any) in FLAGS {
        for u in required(p, name, rule, out) {
            for &(flag, want) in exact {
                if flag_values(u, flag) != [want] {
                    finding(
                        out,
                        &u.path,
                        rule,
                        format!("-{flag}={want} must be given once"),
                    );
                }
            }
            for flag in any {
                if !matches!(flag_values(u, flag).as_slice(), [v] if !v.is_empty()) {
                    finding(
                        out,
                        &u.path,
                        rule,
                        format!("-{flag} must be given once with a value"),
                    );
                }
            }
        }
    }
}

fn u12_audit_checkout_and_state(t: &Tree, p: &Parsed, out: &mut Vec<Finding>) {
    for (path, text) in t.files.iter().filter(|(k, _)| k.starts_with("deploy/")) {
        if text.contains(KR_CHECKOUT) {
            finding(
                out,
                path,
                "U12",
                format!("names {KR_CHECKOUT}: the audit runs from its own qdp checkout"),
            );
        }
    }
    let script = format!("{OBS}bin/{AUDIT_SCRIPT}");
    match t.files.get(&script) {
        None => finding(out, &script, "U12", "missing"),
        Some(text) => {
            let lines: Vec<&str> = text.lines().map(str::trim).collect();
            if lines.iter().filter(|l| l.starts_with("venue=")).count() != 1
                || !lines.contains(&"venue=$1")
            {
                finding(
                    out,
                    &script,
                    "U12",
                    "the venue is set once, as venue=$1 (the unit's instance)",
                );
            }
            let states: Vec<&str> = text
                .match_indices("--state")
                .map(|(i, _)| &text[i..])
                .collect();
            let own = |s: &str| states.iter().filter(|r| r.starts_with(s)).count();
            if (states.len(), own(AUDIT_STATE), own(VALUES_STATE), own(SLI_STATE)) != (3, 1, 1, 1) {
                finding(
                    out,
                    &script,
                    "U12",
                    format!("the --state options must be {AUDIT_STATE}, {VALUES_STATE} and {SLI_STATE}, outside the lake"),
                );
            }
            if text.contains("STATE_DIRECTORY=") {
                finding(
                    out,
                    &script,
                    "U12",
                    "STATE_DIRECTORY is set by systemd only",
                );
            }
            let urls: Vec<&str> = text
                .match_indices("--vm-url")
                .map(|(i, _)| &text[i..])
                .collect();
            if urls.is_empty()
                || !urls.iter().all(|r| {
                    r.strip_prefix(AUDIT_VM_URL)
                        .is_some_and(|rest| rest.chars().next().is_none_or(char::is_whitespace))
                })
            {
                finding(
                    out,
                    &script,
                    "U12",
                    format!("every --vm-url must be {AUDIT_VM_URL}"),
                );
            }
            let mut at = Vec::new();
            for &line in AUDIT_SCRIPT_LINES.iter().chain(AUDIT_STAMP_ORDER) {
                let found: Vec<usize> = (0..lines.len()).filter(|&i| lines[i] == line).collect();
                if found.len() != 1 {
                    finding(
                        out,
                        &script,
                        "U12",
                        format!("must hold the line {line:?} once (found {})", found.len()),
                    );
                }
                if AUDIT_STAMP_ORDER.contains(&line) {
                    at.push(found.first().copied());
                }
            }
            if !at.windows(2).all(|w| w[0] < w[1]) {
                finding(
                    out,
                    &script,
                    "U12",
                    format!("the lines {AUDIT_STAMP_ORDER:?} must come in this order"),
                );
            }
        }
    }
    for u in required(p, AUDIT, "U12", out) {
        expect(
            u,
            "U12",
            ("Service", "StateDirectory", Is("qdp-crypto-audit")),
            out,
        );
        if !env_values(&environment(u), "STATE_DIRECTORY").is_empty() {
            finding(
                out,
                &u.path,
                "U12",
                "STATE_DIRECTORY is set by systemd only",
            );
        }
    }
}

fn u13_venues(t: &Tree, p: &Parsed, out: &mut Vec<Finding>) {
    let path = format!("{OBS}venues.toml");
    let venues: Option<Vec<&str>> = p
        .toml
        .get(&path)
        .and_then(|v| v.get("venues"))
        .and_then(|v| v.as_array())
        .and_then(|a| a.iter().map(|v| v.as_str()).collect());
    let Some(venues) = venues.filter(|v| !v.is_empty()) else {
        finding(
            out,
            &path,
            "U13",
            "venues must be a non-empty list of venue names",
        );
        return;
    };
    for v in venues {
        for registry in [
            "crates/md-collector/src/registry.rs",
            "crates/md-archiver/src/registry.rs",
        ] {
            let literal = format!("\"{v}\" => Some(");
            if !t.files.get(registry).is_some_and(|s| s.contains(&literal)) {
                finding(
                    out,
                    &path,
                    "U13",
                    format!("{v} is not a registered venue in {registry}"),
                );
            }
        }
    }
}

/// `pattern` with `*` matching any run of characters other than `/`.
fn glob(pattern: &str, s: &str) -> bool {
    match pattern.split_once('*') {
        None => pattern == s,
        Some((head, tail)) => {
            let Some(rest) = s.strip_prefix(head) else {
                return false;
            };
            (0..=rest.len())
                .filter(|&i| rest.is_char_boundary(i))
                .take_while(|&i| !rest[..i].contains('/'))
                .any(|i| glob(tail, &rest[i..]))
        }
    }
}

/// Every `/etc/hl-oms-obs/…` and `/usr/local/lib/hl-oms-obs/…` path or glob
/// that a unit's command line or environment names.
fn install_paths(u: &Unit) -> Vec<&str> {
    let mut lines = exec_lines(u);
    lines.extend(u.ini.values("Service", "Environment"));
    let mut found = Vec::new();
    for line in lines {
        for prefix in ["/etc/hl-oms-obs/", "/usr/local/lib/hl-oms-obs/"] {
            for (i, _) in line.match_indices(prefix) {
                let rest = &line[i..];
                let end = rest
                    .find(|c: char| c.is_whitespace() || c == '"' || c == '\'')
                    .unwrap_or(rest.len());
                found.push(&rest[..end]);
            }
        }
    }
    found
}

fn not_installed(src: &str) -> bool {
    NOT_INSTALLED.contains(&src) || NOT_INSTALLED_DIRS.iter().any(|d| src.starts_with(d))
}

/// The install path a source file must have, and its mode.
fn install_target(src: &str) -> (String, &'static str) {
    let name = file_name(src);
    if [".service", ".timer", ".slice"]
        .iter()
        .any(|e| name.ends_with(e))
    {
        (format!("/etc/systemd/system/{name}"), "0644")
    } else if src.starts_with("bin/") {
        (format!("/usr/local/lib/hl-oms-obs/{name}"), "0755")
    } else if src.starts_with("polkit/") {
        (format!("/etc/polkit-1/rules.d/{name}"), "0644")
    } else {
        (format!("/etc/hl-oms-obs/{src}"), "0644")
    }
}

/// The program of each command line of a unit: its first word, without
/// systemd's prefixes (`-`, `@`, `:`, `+`, `!`).
fn programs(u: &Unit) -> Vec<&str> {
    exec_lines(u)
        .into_iter()
        .filter_map(|l| l.split_whitespace().next())
        .map(|w| w.trim_start_matches(['-', '@', ':', '+', '!']))
        .collect()
}

/// `(package, dst, mode)` of every `[[binary]]` of the install map; a
/// malformed entry is a finding and is left out.
fn binary_entries(p: &Parsed, out: &mut Vec<Finding>) -> Vec<(String, String, String)> {
    let path = format!("{OBS}install.toml");
    let bins = p
        .toml
        .get(&path)
        .and_then(|v| v.get("binary"))
        .and_then(|v| v.as_array());
    let mut entries = Vec::new();
    for (i, b) in bins.into_iter().flatten().enumerate() {
        let get = |k: &str| b.get(k).and_then(|v| v.as_str()).map(str::to_string);
        match (get("package"), get("dst"), get("mode")) {
            (Some(pk), Some(d), Some(m)) => entries.push((pk, d, m)),
            _ => finding(
                out,
                &path,
                "U14",
                format!("[[binary]] {i} needs package, dst and mode as strings"),
            ),
        }
    }
    entries
}

/// `(src, dst, mode)` of every entry of the install map; a malformed entry
/// is a finding and is left out.
pub fn install_entries(p: &Parsed, out: &mut Vec<Finding>) -> Vec<(String, String, String)> {
    let path = format!("{OBS}install.toml");
    let Some(files) = p
        .toml
        .get(&path)
        .and_then(|v| v.get("file"))
        .and_then(|v| v.as_array())
    else {
        finding(out, &path, "U14", "no [[file]] entries");
        return Vec::new();
    };
    let mut entries = Vec::new();
    for (i, f) in files.iter().enumerate() {
        let get = |k: &str| f.get(k).and_then(|v| v.as_str()).map(str::to_string);
        match (get("src"), get("dst"), get("mode")) {
            (Some(s), Some(d), Some(m)) => entries.push((s, d, m)),
            _ => finding(
                out,
                &path,
                "U14",
                format!("entry {} needs src, dst and mode as strings", i + 1),
            ),
        }
    }
    entries
}

fn u14_install_map(t: &Tree, p: &Parsed, out: &mut Vec<Finding>) {
    let path = format!("{OBS}install.toml");
    let entries = install_entries(p, out);
    let mut dsts = BTreeSet::new();
    for (src, dst, mode) in &entries {
        if !t.files.contains_key(&format!("{OBS}{src}")) {
            finding(out, &path, "U14", format!("src {src} does not exist"));
        }
        if not_installed(src) {
            finding(out, &path, "U14", format!("{src} is not installed"));
        }
        if !dsts.insert(dst.as_str()) {
            finding(out, &path, "U14", format!("dst {dst} is given twice"));
        }
        let (want_dst, want_mode) = install_target(src);
        if *dst != want_dst || mode != want_mode {
            finding(
                out,
                &path,
                "U14",
                format!(
                    "{src} must install to {want_dst} with mode {want_mode} (found {dst} {mode})"
                ),
            );
        }
    }
    let srcs: BTreeSet<&str> = entries.iter().map(|(s, _, _)| s.as_str()).collect();
    for file in t.files.keys().filter_map(|k| k.strip_prefix(OBS)) {
        if !not_installed(file) && !srcs.contains(file) {
            finding(out, &path, "U14", format!("{file} has no install entry"));
        }
    }
    let bins = binary_entries(p, out);
    let mut seen = BTreeSet::new();
    for (package, dst, mode) in &bins {
        if !seen.insert(dst.as_str()) {
            finding(out, &path, "U14", format!("binary dst {dst} is given twice"));
        }
        if *dst != format!("{BIN_DIR}{package}") || mode != BIN_MODE {
            finding(
                out,
                &path,
                "U14",
                format!(
                    "binary {package} must install to {BIN_DIR}{package} with mode {BIN_MODE} (found {dst} {mode})"
                ),
            );
        }
        if !p.units.iter().any(|u| programs(u).contains(&dst.as_str())) {
            finding(
                out,
                &path,
                "U14",
                format!("binary {dst}: no unit runs it"),
            );
        }
    }
    for u in p
        .units
        .iter()
        .filter(|u| u.name == RELAY || HANDLERS.contains(&u.name.as_str()))
    {
        let runs = programs(u);
        if runs.is_empty() || !runs.iter().all(|r| bins.iter().any(|(_, d, _)| d == r)) {
            finding(
                out,
                &u.path,
                "U14",
                "its program is no [[binary]] dst of the install map",
            );
        }
    }
    for u in &p.units {
        for want in install_paths(u) {
            if !dsts.iter().any(|d| glob(want, d)) {
                finding(
                    out,
                    &u.path,
                    "U14",
                    format!("{want} is no install path of the install map"),
                );
            }
        }
    }
}

fn u15_identity(p: &Parsed, out: &mut Vec<Finding>) {
    for u in &p.units {
        if u.ini.values("Service", "User").contains(&"root") {
            finding(
                out,
                &u.path,
                "U15",
                "User=root is not written out: a unit without User= runs as root",
            );
        }
    }
    for name in STACK.iter().map(|(n, _)| n).chain(HANDLERS) {
        for u in named(p, name) {
            expect(u, "U15", ("Service", "User", Is("hlobs")), out);
        }
    }
    // The four programs that write the lake: one account, so that each can
    // replace the others' files, and no rights outside the lake.
    for name in LAKE_WRITERS {
        for u in required(p, name, "U15", out) {
            expect(u, "U15", ("Service", "User", Is(LAKE_USER)), out);
            expect(u, "U15", ("Service", "Group", Is(LAKE_USER)), out);
        }
    }
    for name in [ARCHIVER, AUDIT] {
        for u in required(p, name, "U15", out) {
            expect(u, "U15", ("Service", "ExecStartPre", Is(LOCK_FILE)), out);
        }
    }
}

/// The paths of a `ReadOnlyPaths=`/`ReadWritePaths=` key, without systemd's
/// `-` (ignore if missing) and `+` prefixes and a trailing `/`.
fn path_list(u: &Unit, key: &str) -> Vec<String> {
    u.ini
        .values("Service", key)
        .into_iter()
        .flat_map(words)
        .map(|w| {
            let p = w.trim_start_matches(['-', '+']);
            match p.trim_end_matches('/') {
                "" => "/".to_string(),
                q => q.to_string(),
            }
        })
        .collect()
}

/// `dir` is `path` or one of its parents.
fn covers(dir: &str, path: &str) -> bool {
    dir == "/" || dir == path || path.starts_with(&format!("{dir}/"))
}

/// Whether a command line runs `md-lake verify` or the audit script.
fn runs(u: &Unit) -> (bool, bool) {
    let (mut verify, mut audit) = (false, false);
    for line in exec_lines(u) {
        let w = words(line);
        for (i, word) in w.iter().enumerate() {
            let name = file_name(word);
            verify |= name == "md-lake" && w.get(i + 1).is_some_and(|n| n == "verify");
            audit |= name == AUDIT_SCRIPT;
        }
    }
    (verify, audit)
}

fn u16_lake_writes(p: &Parsed, out: &mut Vec<Finding>) {
    for u in &p.units {
        let (verify, audit) = runs(u);
        if !verify && !audit {
            continue;
        }
        let mut read_only = path_list(u, "ReadOnlyPaths");
        if u.ini.values("Service", "ProtectSystem").contains(&"strict") {
            read_only.push("/".to_string());
        }
        let writes = path_list(u, "ReadWritePaths");
        if read_only.iter().any(|d| covers(d, L0)) && !writes.iter().any(|w| w == VERIFY_DIR) {
            finding(
                out,
                &u.path,
                "U16",
                format!("md-lake verify writes {VERIFY_DIR}: list it in ReadWritePaths="),
            );
        }
        if audit && !writes.iter().any(|w| w == AUDIT_DIR) {
            finding(
                out,
                &u.path,
                "U16",
                format!("the auditor writes {AUDIT_DIR}: list it in ReadWritePaths="),
            );
        }
    }
    for u in named(p, AUDIT) {
        for &row in AUDIT_PATHS {
            expect(u, "U16", row, out);
        }
        if env_values(&environment(u), "LAKE") != [AUDIT_LAKE] {
            finding(
                out,
                &u.path,
                "U16",
                format!("LAKE is set once, as {AUDIT_LAKE}: the lake its path lines name"),
            );
        }
    }
}

/// The first `%` specifier of `line` that is not `%i`, `%I`, `%n` or `%%`.
fn bad_specifier(line: &str) -> Option<String> {
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if c == '%' {
            match chars.next() {
                Some('i' | 'I' | 'n' | '%') => {}
                Some(x) => return Some(format!("%{x}")),
                None => return Some("%".to_string()),
            }
        }
    }
    None
}

fn u17_exec_text(p: &Parsed, out: &mut Vec<Finding>) {
    for u in &p.units {
        for line in exec_lines(u) {
            if line.contains("$(") || line.contains('`') {
                finding(
                    out,
                    &u.path,
                    "U17",
                    "an Exec* line runs no shell: no $( or backtick",
                );
            }
            if let Some(spec) = bad_specifier(line) {
                finding(
                    out,
                    &u.path,
                    "U17",
                    format!("{spec} in an Exec* line: only %i, %I, %n and %%"),
                );
            }
        }
    }
}

fn u18_stack_settings(p: &Parsed, out: &mut Vec<Finding>) {
    for &(name, writes) in STACK {
        for u in required(p, name, "U18", out) {
            for &row in STACK_SETTINGS {
                expect(u, "U18", row, out);
            }
            expect(u, "U18", ("Service", "ReadWritePaths", writes), out);
        }
    }
    for name in HANDLERS {
        for u in required(p, name, "U18", out) {
            for &row in HANDLER_SANDBOX {
                expect(u, "U18", row, out);
            }
        }
    }
}

fn u19_bounded_runs(p: &Parsed, out: &mut Vec<Finding>) {
    for name in BOUNDED {
        for u in required(p, name, "U19", out) {
            expect(
                u,
                "U19",
                ("Service", "TimeoutStartSec", Is(RUN_TIMEOUT)),
                out,
            );
            expect(u, "U19", ("Service", "TimeoutSec", Absent), out);
        }
    }
    for u in named(p, "md-archiver@.service") {
        // L1 is never deleted; one topic-day in memory per thread.
        let env = environment(u);
        if env_values(&env, "RETAIN_ARGS") != [""] {
            finding(
                out,
                &u.path,
                "U19",
                "Environment= must set an empty RETAIN_ARGS= once",
            );
        }
        let threads = flag_values(u, "threads");
        if !matches!(threads.as_slice(), [v] if resolve(&env, v) == Ok("1")) {
            finding(out, &u.path, "U19", "--threads must be given once as 1");
        }
        if !flag_values(u, "retain-l1-days").is_empty() {
            finding(out, &u.path, "U19", "--retain-l1-days must not be given");
        }
    }
    // Every value the check reads comes from the unit file itself.
    for u in &p.units {
        if !u.ini.any("EnvironmentFile").is_empty() {
            finding(
                out,
                &u.path,
                "U19",
                "no EnvironmentFile=: the check cannot read its values",
            );
        }
    }
}

/// The unit's one pinned `ExecStart=` and no other `Exec*` line.
fn one_command(u: &Unit, rule: &'static str, command: &'static str, out: &mut Vec<Finding>) {
    expect(u, rule, ("Service", "ExecStart", Is(command)), out);
    for (section, key, _) in &u.ini.entries {
        if key.starts_with("Exec") && !(section == "Service" && key == "ExecStart") {
            finding(
                out,
                &u.path,
                rule,
                format!("no [{section}] {key}=: the unit runs its one command only"),
            );
        }
    }
}

fn u20_oms_started_by_a_person(t: &Tree, p: &Parsed, out: &mut Vec<Finding>) {
    for u in required(p, OMS, "U20", out) {
        expect(u, "U20", ("Service", "Restart", Is("no")), out);
        expect(u, "U20", ("Service", "Type", Is("simple")), out);
        one_command(u, "U20", OMS_EXEC, out);
        for key in OMS_NO_RESTART {
            if !u.ini.any(key).is_empty() {
                finding(
                    out,
                    &u.path,
                    "U20",
                    format!("no {key}=: it could bring a stopped OMS back"),
                );
            }
        }
        if u.ini.entries.iter().any(|(s, _, _)| s == "Install") {
            finding(
                out,
                &u.path,
                "U20",
                "no [Install] section: the OMS is never enabled",
            );
        }
    }
    // Another unit may order itself against the OMS or the watcher, nothing
    // more: a dependency, a command or an [Install] line could start the OMS
    // or stop the watcher. Without the suffix systemctl still finds the
    // unit, so the bare name counts.
    for name in [OMS, WATCHER] {
        for u in p.units.iter().filter(|u| u.name != name) {
            for (section, key, value) in &u.ini.entries {
                let ordering = section == "Unit" && (key == "After" || key == "Before");
                if !ordering && value.contains(name.trim_end_matches(".service")) {
                    finding(
                        out,
                        &u.path,
                        "U20",
                        format!("[{section}] {key} names {name}: only After= and Before= may"),
                    );
                }
            }
        }
    }
    for path in t.files.keys().filter(|k| k.starts_with("deploy/")) {
        if OMS_ACTIVATORS.contains(&file_name(path)) {
            finding(
                out,
                path,
                "U20",
                format!("a unit of this name starts {OMS} without naming it"),
            );
        }
    }
}

fn u21_watcher_restart(p: &Parsed, out: &mut Vec<Finding>) {
    for u in required(p, WATCHER, "U21", out) {
        for &row in WATCHER_SETTINGS {
            expect(u, "U21", row, out);
        }
        one_command(u, "U21", WATCHER_EXEC, out);
        for key in WATCHER_NO_GIVE_UP {
            if !u.ini.any(key).is_empty() {
                finding(
                    out,
                    &u.path,
                    "U21",
                    format!("no {key}=: a crashed watcher must come back"),
                );
            }
        }
        for key in NO_FOLLOW {
            if !u.ini.any(key).is_empty() {
                finding(
                    out,
                    &u.path,
                    "U21",
                    format!("no {key}=: the watcher must outlive a stop of the OMS"),
                );
            }
        }
        let after: Vec<String> = u
            .ini
            .values("Unit", "After")
            .into_iter()
            .flat_map(words)
            .collect();
        if !after.iter().any(|w| w == OMS) {
            finding(
                out,
                &u.path,
                "U21",
                format!("[Unit] After= must hold {OMS}: at shutdown the watcher stops first"),
            );
        }
    }
}

/// The text line by line, the whitespace inside each line collapsed and
/// blank lines dropped. Lines are kept: a `//` comment ends at its line, so
/// a rule joined into one line is all comment and grants nothing.
fn normalised(text: &str) -> Vec<String> {
    text.lines()
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|l| !l.is_empty())
        .collect()
}

fn u22_identities(t: &Tree, p: &Parsed, out: &mut Vec<Finding>) {
    let oms: Vec<&Unit> = required(p, OMS, "U22", out);
    for u in &oms {
        expect(u, "U22", ("Service", "User", Is(OMS_USER)), out);
        expect(u, "U22", ("Service", "Group", Is(OMS_USER)), out);
        expect(u, "U22", ("Service", "UMask", Is("0027")), out);
    }
    for u in required(p, WATCHER, "U22", out) {
        for key in ["User", "Group"] {
            let want = oms.first().map(|o| o.ini.values("Service", key));
            if want.is_none_or(|w| u.ini.values("Service", key) != w) {
                finding(
                    out,
                    &u.path,
                    "U22",
                    format!(
                        "[Service] {key} must be the OMS's: admin.sock and monitor.sock accept its uid only"
                    ),
                );
            }
        }
    }
    for u in required(p, PROJECTOR, "U22", out) {
        expect(u, "U22", ("Service", "User", Is("hlobs")), out);
        expect(
            u,
            "U22",
            ("Service", "SupplementaryGroups", Is(OMS_USER)),
            out,
        );
    }
    for u in required(p, EXPORT, "U22", out) {
        expect(u, "U22", ("Service", "User", Absent), out);
    }
    let rules: Vec<(&String, &String)> = t
        .files
        .iter()
        .filter(|(k, _)| k.starts_with(POLKIT_DIR))
        .collect();
    match rules.as_slice() {
        [(path, text)] => {
            if normalised(text) != normalised(POLKIT_RULE) {
                finding(
                    out,
                    path,
                    "U22",
                    "the polkit rule must be the pinned one: StopUnit of oms-node.service by hloms only",
                );
            }
        }
        _ => finding(
            out,
            POLKIT_DIR,
            "U22",
            format!(
                "exactly one polkit rule, the stop permission (found {})",
                rules.len()
            ),
        ),
    }
    // The install map's own findings are U14's.
    for (src, dst, _) in install_entries(p, &mut Vec::new()) {
        if src.starts_with("polkit/") && !dst.starts_with(POLKIT_DST) {
            finding(
                out,
                &format!("{OBS}install.toml"),
                "U22",
                format!("{src} must install under {POLKIT_DST}, where polkitd reads it"),
            );
        }
    }
}

/// Whether a command line of the unit takes a lock under `/run/lock/`.
fn locks_under_run_lock(u: &Unit) -> bool {
    exec_lines(u).into_iter().any(|line| {
        let w = words(line);
        w.first().is_some_and(|c| c == "/usr/bin/flock")
            && w.get(1).is_some_and(|l| l.starts_with("/run/lock/"))
    })
}

fn u23_journal_and_state(p: &Parsed, out: &mut Vec<Finding>) {
    for name in std::iter::once(&OMS).chain(JOURNAL_READERS) {
        for u in required(p, name, "U23", out) {
            expect(
                u,
                "U23",
                ("Unit", "AssertPathIsMountPoint", Is(JOURNAL_FS)),
                out,
            );
            let mounts: Vec<String> = u
                .ini
                .values("Unit", "RequiresMountsFor")
                .into_iter()
                .flat_map(words)
                .collect();
            if !mounts.iter().any(|m| m == JOURNAL_FS) {
                finding(
                    out,
                    &u.path,
                    "U23",
                    format!("[Unit] RequiresMountsFor= must hold {JOURNAL_FS}"),
                );
            }
        }
    }
    for u in named(p, OMS) {
        expect(u, "U23", ("Service", "ReadWritePaths", Is(JOURNAL_DATA)), out);
    }
    for name in JOURNAL_READERS {
        for u in named(p, name) {
            expect(u, "U23", ("Service", "ReadOnlyPaths", Is(JOURNAL_DATA)), out);
            let writes = path_list(u, "ReadWritePaths");
            if writes
                .iter()
                .any(|w| covers(w, JOURNAL_DATA) || covers(JOURNAL_DATA, w))
            {
                finding(
                    out,
                    &u.path,
                    "U23",
                    format!("only the OMS writes {JOURNAL_DATA}: no ReadWritePaths= in it"),
                );
            }
        }
    }
    for u in named(p, EXPORT) {
        let mut writes = path_list(u, "ReadWritePaths");
        writes.sort();
        if u.ini.values("Service", "ReadWritePaths").len() != 1 || writes != EXPORT_WRITES {
            finding(
                out,
                &u.path,
                "U23",
                format!("[Service] ReadWritePaths must be exactly {EXPORT_WRITES:?}, on one line"),
            );
        }
    }
    for u in &p.units {
        if locks_under_run_lock(u)
            && u.ini.values("Service", "ProtectSystem").contains(&"strict")
            && !path_list(u, "ReadWritePaths")
                .iter()
                .any(|w| covers(w, RUN_LOCK))
        {
            finding(
                out,
                &u.path,
                "U23",
                format!(
                    "flock creates its lock file under a read-only {RUN_LOCK}: list it in ReadWritePaths="
                ),
            );
        }
        let runtime: Vec<String> = u
            .ini
            .any("RuntimeDirectory")
            .into_iter()
            .flat_map(words)
            .collect();
        if runtime.iter().any(|d| d == MARKER_DIR) {
            finding(
                out,
                &u.path,
                "U23",
                "no RuntimeDirectory=hl-oms: a kill marker on tmpfs is gone after a reboot",
            );
        }
    }
    for name in [OMS, WATCHER] {
        for u in named(p, name) {
            expect(u, "U23", ("Service", "StateDirectory", Is(MARKER_DIR)), out);
            expect(u, "U23", ("Service", "StateDirectoryMode", Is("0700")), out);
        }
    }
    for u in named(p, PROJECTOR) {
        expect(
            u,
            "U23",
            ("Service", "StateDirectory", Is("oms-projector")),
            out,
        );
        // The projector reads /proc/locks for the journal's LOCK.
        expect(u, "U23", ("Service", "ProcSubset", Absent), out);
    }
}

fn u24_sandbox(p: &Parsed, out: &mut Vec<Finding>) {
    for name in std::iter::once(&OMS).chain(JOURNAL_READERS) {
        for u in named(p, name) {
            for &row in OMS_SANDBOX {
                expect(u, "U24", row, out);
            }
        }
    }
    // The OMS's stop covers its drain, final snapshot and up to 30 s of alert
    // flush; the two hold a Bybit API secret, which a core dump would write.
    for (name, stop) in [(OMS, "60"), (WATCHER, "30")] {
        for u in named(p, name) {
            expect(u, "U24", ("Service", "LimitCORE", Is("0")), out);
            expect(u, "U24", ("Service", "TimeoutStopSec", Is(stop)), out);
        }
    }
    for u in named(p, PROJECTOR) {
        expect(u, "U24", ("Service", "Slice", Is("trading.slice")), out);
    }
    for u in named(p, EXPORT) {
        if u.ini.values("Service", "Slice").contains(&"trading.slice") {
            finding(
                out,
                &u.path,
                "U24",
                "the export is a daily job: not in trading.slice",
            );
        }
    }
}

fn u25_job_handlers(p: &Parsed, out: &mut Vec<Finding>) {
    for name in ALERTED_JOBS {
        for u in required(p, name, "U25", out) {
            for &(key, want) in JOB_HOOKS {
                expect(u, "U25", ("Unit", key, Is(want)), out);
            }
        }
    }
    // The handlers are named by the jobs' two hooks only (and run their
    // own binary): a handler started any other way posts for a unit that
    // did not end.
    for u in &p.units {
        let job = ALERTED_JOBS.contains(&u.name.as_str());
        let handler = HANDLERS.contains(&u.name.as_str());
        for (section, key, value) in &u.ini.entries {
            let hook = job && section == "Unit" && JOB_HOOKS.iter().any(|(k, _)| k == key);
            let own = handler && section == "Service" && key == "ExecStart";
            if !hook && !own && HANDLER_NAMES.iter().any(|n| value.contains(n)) {
                finding(
                    out,
                    &u.path,
                    "U25",
                    format!(
                        "[{section}] {key} names a daily-job handler: only the four jobs' OnFailure= and OnSuccess= may"
                    ),
                );
            }
        }
    }
    for &(name, command) in HANDLER_EXEC {
        for u in required(p, name, "U25", out) {
            // The pinned line holds the addresses, 127.0.0.1:9093 and
            // 127.0.0.1:8428.
            one_command(u, "U25", command, out);
            for &row in HANDLER_SETTINGS {
                expect(u, "U25", row, out);
            }
            for key in ["OnFailure", "OnSuccess"] {
                if !u.ini.any(key).is_empty() {
                    finding(
                        out,
                        &u.path,
                        "U25",
                        format!("no {key}=: a failed handler starts nothing (no loop)"),
                    );
                }
            }
        }
    }
}

fn u26_archiver_metrics(p: &Parsed, out: &mut Vec<Finding>) {
    // The seal's task results; its own network is Telegram too.
    for u in required(p, SEAL, "U26", out) {
        if flag_values(u, "vm") != [ARCHIVER_VM] {
            finding(
                out,
                &u.path,
                "U26",
                format!("--vm must be given once as {ARCHIVER_VM}"),
            );
        }
    }
    for u in required(p, ARCHIVER, "U26", out) {
        if flag_values(u, "vm") != [ARCHIVER_VM] {
            finding(
                out,
                &u.path,
                "U26",
                format!("--vm must be given once as {ARCHIVER_VM}"),
            );
        }
        for &row in ARCHIVER_NET {
            expect(u, "U26", row, out);
        }
    }
}

// Tests.

use crate::assert_rules;

const SYS: &str = "deploy/observability/systemd/";
const INSTALL: &str = "deploy/observability/install.toml";

fn unit(name: &str) -> String {
    format!("{SYS}{name}")
}

/// The real tree with `from` replaced by `to` in one unit.
fn with(name: &str, from: &str, to: &str) -> Tree {
    let mut t = Tree::real();
    t.replace(&unit(name), from, to);
    t
}

fn plant(name: &str, from: &str, to: &str, rules: &[&str]) {
    assert_rules(&crate::check(&with(name, from, to)), rules);
}

/// Adds a file and its install entry.
fn add_installed(t: &mut Tree, src: &str, text: &str, dst: &str, mode: &str) {
    t.set(&format!("{OBS}{src}"), text);
    let mut map = t.files[INSTALL].clone();
    map.push_str(&format!(
        "\n[[file]]\nsrc = \"{src}\"\ndst = \"{dst}\"\nmode = \"{mode}\"\n"
    ));
    t.set(INSTALL, &map);
}

#[test]
fn a_collector_unit_without_restart_always_fails() {
    plant("md-collector@.service", "Restart=always\n", "", &["U3"]);
    plant(
        "md-collector@.service",
        "Restart=always\n",
        "Restart=on-failure\n",
        &["U3"],
    );
    plant(
        "md-collector@.service",
        "Restart=always\n",
        "Restart=always\nRestart=no\n",
        &["U3"],
    );
    plant(
        "md-collector@.service",
        "RestartSec=2\n",
        "RestartSec=5\n",
        &["U3"],
    );
    plant(
        "md-collector@.service",
        "RestartPreventExitStatus=2\n",
        "",
        &["U3"],
    );
    plant(
        "md-collector@.service",
        "Type=notify\n",
        "Type=simple\n",
        &["U3"],
    );
    plant(
        "md-collector@.service",
        "NotifyAccess=main\n",
        "NotifyAccess=all\n",
        &["U3"],
    );
    // The unit itself gone.
    let mut t = Tree::real();
    t.remove(&unit("md-collector@.service"));
    let f = crate::check(&t);
    assert!(
        f.iter().any(|x| x.rule == "U3" && x.text == "missing"),
        "{f:?}"
    );
}

#[test]
fn a_collector_unit_without_watchdog_sec_fails() {
    plant("md-collector@.service", "WatchdogSec=30s\n", "", &["U3"]);
    plant(
        "md-collector@.service",
        "WatchdogSec=30s\n",
        "WatchdogSec=0\n",
        &["U3"],
    );
}

#[test]
fn a_collector_unit_with_a_start_limit_fails() {
    plant(
        "md-collector@.service",
        "StartLimitIntervalSec=0\n",
        "",
        &["U3"],
    );
    plant(
        "md-collector@.service",
        "StartLimitIntervalSec=0\n",
        "StartLimitIntervalSec=10s\n",
        &["U3"],
    );
    // In [Service] the key does not lift the limit.
    plant(
        "md-collector@.service",
        "StartLimitIntervalSec=0\n\n[Service]\n",
        "\n[Service]\nStartLimitIntervalSec=0\n",
        &["U3"],
    );
    // The older name, or the key again in [Service], brings a limit back.
    for to in [
        "StartLimitIntervalSec=0\nStartLimitInterval=10s\n",
        "StartLimitIntervalSec=0\n\n[Service]\nStartLimitIntervalSec=10s\n[Unit]\n",
        "StartLimitIntervalSec=0\n\n[Service]\nStartLimitInterval=10s\n[Unit]\n",
    ] {
        plant(
            "md-collector@.service",
            "StartLimitIntervalSec=0\n",
            to,
            &["U3"],
        );
    }
}

#[test]
fn a_collector_unit_with_a_restart_back_off_fails() {
    plant(
        "md-collector@.service",
        "RestartSec=2\n",
        "RestartSec=2\nRestartSteps=5\n",
        &["U3"],
    );
    plant(
        "md-collector@.service",
        "RestartSec=2\n",
        "RestartSec=2\nRestartMaxDelaySec=60\n",
        &["U3"],
    );
}

#[test]
fn a_collector_unit_without_oom_score_adjust_fails() {
    plant(
        "md-collector@.service",
        "OOMScoreAdjust=-900\n",
        "",
        &["U3"],
    );
    plant(
        "md-collector@.service",
        "OOMScoreAdjust=-900\n",
        "OOMScoreAdjust=0\n",
        &["U3"],
    );
    plant(
        "md-collector@.service",
        "OOMScoreAdjust=-900\n",
        "OOMScoreAdjust=-500\n",
        &["U3"],
    );
}

#[test]
fn an_oms_or_watcher_unit_without_oom_score_adjust_fails() {
    for name in ["oms-node.service", "watcher.service"] {
        plant(name, "OOMScoreAdjust=-900\n", "", &["U3"]);
        plant(name, "OOMScoreAdjust=-900\n", "OOMScoreAdjust=0\n", &["U3"]);
        plant(
            name,
            "OOMScoreAdjust=-900\n",
            "OOMScoreAdjust=-900\nOOMScoreAdjust=-1000\n",
            &["U3"],
        );
    }
    // The rest of the protected group: the slice, the reservation (half the
    // cap) and the I/O weight.
    plant("oms-node.service", "MemoryMin=256M\n", "MemoryMin=128M\n", &["U3"]);
    plant("watcher.service", "IOWeight=1000\n", "", &["U3"]);
    plant(
        "watcher.service",
        "Slice=trading.slice\n",
        "Slice=system.slice\n",
        &["U3"],
    );
    plant(
        "oms-node.service",
        "IOWeight=1000\n",
        "IOWeight=1000\nMemoryHigh=256M\n",
        &["U3"],
    );
}

#[test]
fn an_oms_or_watcher_unit_without_memory_swap_max_zero_fails() {
    for name in ["oms-node.service", "watcher.service"] {
        plant(name, "MemorySwapMax=0\n", "", &["U3"]);
        plant(name, "MemorySwapMax=0\n", "MemorySwapMax=1G\n", &["U3"]);
    }
}

#[test]
fn a_collector_unit_without_memory_swap_max_zero_fails() {
    plant("md-collector@.service", "MemorySwapMax=0\n", "", &["U3"]);
    plant(
        "md-collector@.service",
        "MemorySwapMax=0\n",
        "MemorySwapMax=1G\n",
        &["U3"],
    );
}

#[test]
fn a_collector_unit_with_wrong_memory_min_or_io_weight_fails() {
    // A smaller reservation still fits the slice: U3 alone.
    plant(
        "md-collector@.service",
        "MemoryMin=512M\n",
        "MemoryMin=256M\n",
        &["U3"],
    );
    // A larger one is also more than the slice reserves.
    plant(
        "md-collector@.service",
        "MemoryMin=512M\n",
        "MemoryMin=1G\n",
        &["U3", "U4"],
    );
    plant("md-collector@.service", "MemoryMin=512M\n", "", &["U3"]);
    plant(
        "md-collector@.service",
        "IOWeight=1000\n",
        "IOWeight=100\n",
        &["U3"],
    );
    plant("md-collector@.service", "IOWeight=1000\n", "", &["U3"]);
    // A throttle below the cap would stall it before the kernel protects it.
    plant(
        "md-collector@.service",
        "IOWeight=1000\n",
        "IOWeight=1000\nMemoryHigh=64M\n",
        &["U3"],
    );
    // Outside the slice its reservation is not counted there.
    plant(
        "md-collector@.service",
        "Slice=trading.slice\n",
        "Slice=system.slice\n",
        &["U3"],
    );
    // Half of the cap, in bytes: 512M of 1024M is the same as 512M of 1G.
    plant(
        "md-collector@.service",
        "MemoryMax=1G\n",
        "MemoryMax=1024M\n",
        &[],
    );
}

#[test]
fn the_trading_slice_reserves_its_units_memory() {
    // One more unit in the slice: 818M + 100M > 818M.
    plant(
        "vmalert-metrics.service",
        "MemoryMax=200M\n",
        "MemoryMax=200M\nSlice=trading.slice\nMemoryMin=100M\n",
        &["U4"],
    );
    plant(
        "trading.slice",
        "MemoryMin=818M\n",
        "MemoryMin=512M\n",
        &["U4"],
    );
    // 512M (collector) + 256M (OMS) + 50M (watcher), one byte short.
    plant(
        "trading.slice",
        "MemoryMin=818M\n",
        "MemoryMin=857735167\n",
        &["U4"],
    );
    plant(
        "trading.slice",
        "MemoryMin=818M\n",
        "MemoryMin=857735168\n",
        &[],
    );
    plant("trading.slice", "MemoryMin=818M\n", "", &["U4"]);
    plant(
        "trading.slice",
        "CPUWeight=1000\n",
        "CPUWeight=100\n",
        &["U4"],
    );
    plant("trading.slice", "MemoryMin=818M\n", "MemoryMin=1G\n", &[]);
    let mut t = Tree::real();
    t.remove(&unit("trading.slice"));
    assert_rules(&crate::check(&t), &["U4", "U14"]);
}

#[test]
fn a_service_without_memory_max_fails() {
    // A plain unit and a template unit.
    plant(
        "victoriametrics.service",
        "MemoryMax=1G\n",
        "",
        &["U1", "U6"],
    );
    plant("md-lake-seal@.service", "MemoryMax=1G\n", "", &["U1", "U6"]);
    plant(
        "md-archiver@.service",
        "MemoryMax=4G\n",
        "MemoryMax=infinity\n",
        &["U1", "U6"],
    );
    plant(
        "grafana.service",
        "MemoryMax=512M\n",
        "MemoryMax=50%\n",
        &["U1", "U6"],
    );
    plant(
        "alertmanager.service",
        "MemoryMax=100M\n",
        "MemoryMax=100M\nMemoryMax=200M\n",
        &["U1", "U6"],
    );
    // A service of no design row still needs a cap.
    let mut t = Tree::real();
    let text = "[Unit]\nDescription=x\n\n[Service]\nType=simple\nUser=hlobs\nExecStart=/bin/true\n";
    add_installed(
        &mut t,
        "systemd/extra@.service",
        text,
        "/etc/systemd/system/extra@.service",
        "0644",
    );
    assert_rules(&crate::check(&t), &["U1"]);
}

#[test]
fn memory_max_follows_the_design_table() {
    plant(
        "vmalert-logs.service",
        "MemoryMax=200M\n",
        "MemoryMax=300M\n",
        &["U6"],
    );
    plant(
        "md-archiver@.service",
        "MemoryMax=4G\n",
        "MemoryMax=8G\n",
        &["U6"],
    );
    plant(
        "md-lake-seal@.service",
        "MemoryMax=1G\n",
        "MemoryMax=2G\n",
        &["U6"],
    );
    plant(
        "md-archiver@.service",
        "MemoryMax=4G\n",
        "MemoryMax=4096M\n",
        &[],
    );
    plant(
        "crypto-lake-audit@.service",
        "MemoryMax=4G\n",
        "MemoryMax=8G\n",
        &["U6"],
    );
    // The OMS, the watcher and the projector (design §8.5), and the export
    // under the daily-job cap.
    plant(
        "oms-projector.service",
        "MemoryMax=100M\n",
        "MemoryMax=200M\n",
        &["U6"],
    );
    plant(
        "oms-export.service",
        "MemoryMax=4G\n",
        "MemoryMax=8G\n",
        &["U6"],
    );
    // A protected unit's reservation follows its cap: U3 sees it too.
    plant(
        "oms-node.service",
        "MemoryMax=512M\n",
        "MemoryMax=1G\n",
        &["U3", "U6"],
    );
    plant(
        "watcher.service",
        "MemoryMax=100M\n",
        "MemoryMax=50M\n",
        &["U3", "U6"],
    );
    for &(name, _) in MEMORY_MAX {
        let mut t = Tree::real();
        t.remove(&unit(name));
        let f = crate::check(&t);
        assert!(
            f.iter()
                .any(|x| x.rule == "U6" && x.file == unit(name) && x.text == "missing"),
            "{name}: {f:?}"
        );
    }
}

#[test]
fn a_oneshot_without_a_timer_fails() {
    plant(
        "victorialogs.service",
        "Type=simple\n",
        "Type=oneshot\n",
        &["U2"],
    );
    let mut t = Tree::real();
    t.remove(&unit("md-archiver@.timer"));
    assert_rules(&crate::check(&t), &["U2", "U5", "U14"]);
}

#[test]
fn a_timer_without_its_service_fails() {
    let mut t = Tree::real();
    let text = "[Unit]\nDescription=x\n\n[Timer]\nOnCalendar=daily\nPersistent=true\n";
    add_installed(
        &mut t,
        "systemd/orphan@.timer",
        text,
        "/etc/systemd/system/orphan@.timer",
        "0644",
    );
    assert_rules(&crate::check(&t), &["U2"]);
    plant(
        "md-lake-seal@.timer",
        "Persistent=true\n",
        "Persistent=true\nUnit=md-archiver@%i.service\n",
        &["U2"],
    );
    let mut t = Tree::real();
    t.remove(&unit("md-lake-seal@.service"));
    // The seal service gone: its timer is an orphan, and its design row,
    // its run bound, its handler hooks and its task results are missing.
    assert_rules(&crate::check(&t), &["U2", "U6", "U14", "U15", "U19", "U25", "U26"]);
}

#[test]
fn the_seal_archiver_and_audit_timers_keep_their_schedule() {
    for &(name, when) in TIMERS {
        let mut t = Tree::real();
        t.remove(&unit(name));
        assert_rules(&crate::check(&t), &["U2", "U5", "U14"]);
        plant(
            name,
            &format!("OnCalendar={when}\n"),
            "OnCalendar=hourly\n",
            &["U5"],
        );
        plant(
            name,
            &format!("OnCalendar={when}\n"),
            &format!("OnCalendar={when}\nOnCalendar=daily\n"),
            &["U5"],
        );
        plant(name, "Persistent=true\n", "", &["U5"]);
        plant(name, "Persistent=true\n", "Persistent=false\n", &["U5"]);
    }
    plant("md-lake-seal@.timer", "*:05:00", "*:02:00", &["U5"]);
    // The audit runs after the archiver's 01:10.
    plant("crypto-lake-audit@.timer", "02:30:00", "01:00:00", &["U5"]);
    plant("crypto-lake-audit@.timer", "Persistent=true\n", "", &["U5"]);
    plant("oms-export.timer", "03:30:00", "00:30:00", &["U5"]);
}

#[test]
fn a_daily_job_without_the_lock_fails() {
    plant(
        "md-archiver@.service",
        "ExecStart=/usr/bin/flock /run/lock/hl-oms-daily.lock ",
        "ExecStart=",
        &["U7"],
    );
    plant(
        "md-archiver@.service",
        "ExecStart=/usr/bin/flock /run/lock/hl-oms-daily.lock ",
        "ExecStart=/usr/bin/flock /run/lock/other.lock ",
        &["U7"],
    );
    plant(
        "md-archiver@.service",
        "Nice=10\n",
        "Nice=10\nExecStartPre=/bin/true\n",
        &["U15", "U7"],
    );
    plant(
        "md-archiver@.service",
        "Nice=10\n",
        "Nice=10\nExecStartPost=/bin/true\n",
        &["U7"],
    );
    // The audit takes the same lock, before the script.
    plant(
        "crypto-lake-audit@.service",
        "ExecStart=/usr/bin/flock /run/lock/hl-oms-daily.lock ",
        "ExecStart=",
        &["U7"],
    );
    plant(
        "crypto-lake-audit@.service",
        "Nice=10\n",
        "Nice=10\nExecStartPre=/usr/local/bin/md-lake verify --venue %i\n",
        &["U15", "U7"],
    );
    // The export takes the same lock.
    plant(
        "oms-export.service",
        "ExecStart=/usr/bin/flock /run/lock/hl-oms-daily.lock ",
        "ExecStart=",
        &["U7"],
    );
    plant(
        "oms-export.service",
        "Nice=10\n",
        "Nice=10\nExecStartPost=/bin/true\n",
        &["U7"],
    );
    let mut t = Tree::real();
    let path = unit("md-archiver@.service");
    let text: String = t.files[&path]
        .lines()
        .filter(|l| !l.starts_with("ExecStart="))
        .map(|l| format!("{l}\n"))
        .collect();
    t.set(&path, &text);
    // With the command go its --lake (U9), --threads (U19) and --vm (U26).
    assert_rules(&crate::check(&t), &["U7", "U9", "U19", "U26"]);
}

#[test]
fn a_listener_off_loopback_fails() {
    plant(
        "victoriametrics.service",
        "-httpListenAddr=127.0.0.1:8428",
        "-httpListenAddr=0.0.0.0:8428",
        &["U8"],
    );
    plant(
        "victoriametrics.service",
        "-httpListenAddr=127.0.0.1:8428",
        "-httpListenAddr=:8428",
        &["U8"],
    );
    plant(
        "victorialogs.service",
        "-httpListenAddr=127.0.0.1:9428",
        "-httpListenAddr=127.0.0.1:",
        &["U8"],
    );
    plant(
        "vmalert-logs.service",
        " -httpListenAddr=127.0.0.1:8881",
        "",
        &["U8"],
    );
    plant(
        "vmalert-metrics.service",
        "-httpListenAddr=127.0.0.1:8880",
        "-httpListenAddr=127.0.0.1:8880 -httpListenAddr=:8882",
        &["U8"],
    );
    plant(
        "alertmanager.service",
        "--web.listen-address=127.0.0.1:9093",
        "--web.listen-address=:9093",
        &["U8"],
    );
    plant(
        "alertmanager.service",
        " --cluster.listen-address=",
        "",
        &["U8"],
    );
    plant(
        "alertmanager.service",
        "--cluster.listen-address=",
        "--cluster.listen-address=0.0.0.0:9094",
        &["U8"],
    );
    // The tools read a flag with one or two dashes, `name=value` or
    // `name value`, and quoted: a second listener in another spelling.
    plant(
        "victoriametrics.service",
        "-httpListenAddr=127.0.0.1:8428",
        "-httpListenAddr=127.0.0.1:8428 --httpListenAddr=0.0.0.0:8429",
        &["U8"],
    );
    plant(
        "victoriametrics.service",
        "-httpListenAddr=127.0.0.1:8428",
        "-httpListenAddr=127.0.0.1:8428 \"-httpListenAddr=0.0.0.0:8429\"",
        &["U8"],
    );
    plant(
        "alertmanager.service",
        "--web.listen-address=127.0.0.1:9093",
        "--web.listen-address=127.0.0.1:9093 --web.listen-address 0.0.0.0:9094",
        &["U8"],
    );
    plant(
        "alertmanager.service",
        "--cluster.listen-address=",
        "--cluster.listen-address= --cluster.listen-address 0.0.0.0:9094",
        &["U8"],
    );
    // Every value counts, also in a unit with no listener rule of its own.
    let mut t = Tree::real();
    let text = "[Unit]\nDescription=x\n\n[Service]\nType=simple\nMemoryMax=1G\nExecStart=/usr/local/bin/x -httpListenAddr=127.0.0.1:1 --httpListenAddr 0.0.0.0:2\n";
    add_installed(
        &mut t,
        "systemd/extra.service",
        text,
        "/etc/systemd/system/extra.service",
        "0644",
    );
    assert_rules(&crate::check(&t), &["U8"]);
    // The same loopback address in another spelling passes.
    plant(
        "victoriametrics.service",
        "-httpListenAddr=127.0.0.1:8428",
        "--httpListenAddr 127.0.0.1:8428",
        &[],
    );
}

#[test]
fn a_store_off_the_lake_disk_fails() {
    plant(
        "victoriametrics.service",
        "-storageDataPath=/mnt/nvme/observability/victoria-metrics",
        "-storageDataPath=/var/lib/vm",
        &["U9"],
    );
    plant(
        "victorialogs.service",
        "-storageDataPath=/mnt/nvme/observability/victoria-logs",
        "-storageDataPath=victoria-logs",
        &["U9"],
    );
    plant(
        "alertmanager.service",
        "--storage.path=/mnt/nvme/observability/alertmanager",
        "--storage.path=/tmp/am",
        &["U9"],
    );
    // The variable's value is checked: LAKE= and --lake ${LAKE} both.
    plant(
        "md-lake-seal@.service",
        "Environment=LAKE=/mnt/nvme/lake\n",
        "Environment=LAKE=/home/x\n",
        &["U9"],
    );
    // --lake ${LAKE} with no Environment=LAKE=.
    plant(
        "md-archiver@.service",
        "Environment=LAKE=/mnt/nvme/lake\n",
        "",
        &["U9"],
    );
    plant(
        "md-archiver@.service",
        "--lake ${LAKE}",
        "--lake /home/x",
        &["U9"],
    );
    plant(
        "md-archiver@.service",
        "--lake ${LAKE}",
        "--lake=$LAKE",
        &[],
    );
    plant(
        "md-archiver@.service",
        "--lake ${LAKE}",
        "--lake $OTHER",
        &["U9"],
    );
    // Every store names its path once, in any spelling; without it the
    // tool writes to a relative default.
    for (name, from, to) in [
        (
            "victoriametrics.service",
            " -storageDataPath=/mnt/nvme/observability/victoria-metrics",
            "",
        ),
        (
            "victoriametrics.service",
            "-storageDataPath=/mnt/nvme/observability/victoria-metrics",
            "--storageDataPath=/var/lib/vm",
        ),
        (
            "victoriametrics.service",
            "-storageDataPath=/mnt/nvme/observability/victoria-metrics",
            "-storageDataPath /var/lib/vm",
        ),
        (
            "victorialogs.service",
            "-storageDataPath=/mnt/nvme/observability/victoria-logs",
            "-storageDataPath=/mnt/nvme/observability/victoria-logs -storageDataPath=/mnt/nvme/x",
        ),
        (
            "alertmanager.service",
            " --storage.path=/mnt/nvme/observability/alertmanager",
            "",
        ),
        (
            "alertmanager.service",
            "--storage.path=/mnt/nvme/observability/alertmanager",
            "--storage.path /var/lib/am",
        ),
        ("md-lake-seal@.service", " --lake ${LAKE}", ""),
        // An empty Environment= clears the variables before it.
        (
            "md-archiver@.service",
            "Environment=LAKE=/mnt/nvme/lake\n",
            "Environment=LAKE=/mnt/nvme/lake\nEnvironment=\n",
        ),
    ] {
        plant(name, from, to, &["U9"]);
    }
    let f = crate::check(&with(
        "md-lake-seal@.service",
        "Environment=LAKE=/mnt/nvme/lake\n",
        "Environment=LAKE=/home/x\n",
    ));
    assert_eq!(f.len(), 2, "both the variable and the flag: {f:?}");
}

#[test]
fn vmalert_units_carry_their_sources_and_intervals() {
    plant(
        "vmalert-metrics.service",
        "-datasource.url=http://127.0.0.1:8428",
        "-datasource.url=http://127.0.0.1:9428",
        &["U11"],
    );
    plant(
        "vmalert-metrics.service",
        "-evaluationInterval=10s",
        "-evaluationInterval=1m",
        &["U11"],
    );
    plant(
        "vmalert-metrics.service",
        "-evaluationInterval=10s",
        "-evaluationInterval=10s -evaluationInterval=1m",
        &["U11"],
    );
    plant(
        "vmalert-metrics.service",
        " -remoteWrite.url=http://127.0.0.1:8428",
        "",
        &["U11"],
    );
    plant(
        "vmalert-metrics.service",
        " -notifier.url=http://127.0.0.1:9093",
        " -notifier.url=",
        &["U11"],
    );
    plant(
        "vmalert-logs.service",
        "-datasource.url=http://127.0.0.1:9428",
        "-datasource.url=http://127.0.0.1:8428",
        &["U11"],
    );
    plant(
        "vmalert-logs.service",
        " -rule.defaultRuleType=vlogs",
        "",
        &["U11"],
    );
    plant(
        "vmalert-logs.service",
        "-evaluationInterval=30s",
        "-evaluationInterval=10s",
        &["U11"],
    );
    plant(
        "vmalert-logs.service",
        " -notifier.url=http://127.0.0.1:9093",
        "",
        &["U11"],
    );
}

#[test]
fn the_stores_keep_their_retention_and_memory_flags() {
    plant(
        "victoriametrics.service",
        "-retentionPeriod=1y",
        "-retentionPeriod=1",
        &["U10"],
    );
    plant(
        "victoriametrics.service",
        " -retentionPeriod=1y",
        "",
        &["U10"],
    );
    plant(
        "victoriametrics.service",
        " -memory.allowedBytes=600MiB",
        "",
        &["U10"],
    );
    plant(
        "victoriametrics.service",
        "-memory.allowedBytes=600MiB",
        "-memory.allowedBytes=",
        &["U10"],
    );
    plant(
        "victorialogs.service",
        "-retentionPeriod=1y",
        "-retentionPeriod=7d",
        &["U10"],
    );
}

#[test]
fn an_unregistered_venue_fails() {
    let venues = format!("{OBS}venues.toml");
    // A listed venue also needs its liveness rules (R6).
    let mut t = Tree::real();
    t.set(&venues, "venues = [\"bybit\", \"okx\"]\ntrading = [\"bybit\"]\n");
    assert_rules(&crate::check(&t), &["R6", "U13"]);
    for text in [
        "venues = []\n",
        "venue = [\"bybit\"]\n",
        "venues = [\"bybit\", 1]\n",
    ] {
        let mut t = Tree::real();
        t.set(&venues, &format!("{text}trading = [\"bybit\"]\n"));
        assert_rules(&crate::check(&t), &["U13"]);
    }
    for registry in [
        "crates/md-collector/src/registry.rs",
        "crates/md-archiver/src/registry.rs",
    ] {
        let mut t = Tree::real();
        t.replace(registry, "\"bybit\" => Some(", "\"bybit2\" => Some(");
        assert_rules(&crate::check(&t), &["U13"]);
    }
    // Without the file the trading list is gone too (R13).
    let mut t = Tree::real();
    t.remove(&venues);
    assert_rules(&crate::check(&t), &["R13", "U13"]);
}

#[test]
fn the_install_map_covers_every_file_and_path() {
    let entry = "\n[[file]]\nsrc = \"systemd/trading.slice\"\ndst = \"/etc/systemd/system/trading.slice\"\nmode = \"0644\"\n";
    let mut t = Tree::real();
    t.replace(INSTALL, entry, "");
    assert_rules(&crate::check(&t), &["U14"]);
    for (from, to) in [
        (
            "src = \"systemd/trading.slice\"",
            "src = \"systemd/nothing.slice\"",
        ),
        (
            "dst = \"/etc/systemd/system/trading.slice\"",
            "dst = \"/etc/systemd/system/md-archiver@.timer\"",
        ),
        (
            "dst = \"/etc/systemd/system/trading.slice\"",
            "dst = \"/etc/hl-oms-obs/systemd/trading.slice\"",
        ),
        (
            "dst = \"/etc/systemd/system/trading.slice\"",
            "dst = \"etc/systemd/system/trading.slice\"",
        ),
        (
            "dst = \"/etc/systemd/system/trading.slice\"\nmode = \"0644\"",
            "dst = \"/etc/systemd/system/trading.slice\"\nmode = \"0755\"",
        ),
        (
            "dst = \"/etc/systemd/system/trading.slice\"\nmode = \"0644\"",
            "dst = \"/etc/systemd/system/trading.slice\"\nmode = 644",
        ),
    ] {
        let mut t = Tree::real();
        t.replace(INSTALL, from, to);
        assert_rules(&crate::check(&t), &["U14"]);
    }
    // The same entry twice: only the second dst is the finding.
    let mut t = Tree::real();
    let map = format!("{}{entry}", t.files[INSTALL]);
    t.set(INSTALL, &map);
    let f = crate::check(&t);
    assert_rules(&f, &["U14"]);
    assert!(f.len() == 1 && f[0].text.contains("given twice"), "{f:?}");
    // A file that is not installed listed as a src.
    let mut t = Tree::real();
    let map = format!(
        "{}\n[[file]]\nsrc = \"venues.toml\"\ndst = \"/etc/hl-oms-obs/venues.toml\"\nmode = \"0644\"\n",
        t.files[INSTALL]
    );
    t.set(INSTALL, &map);
    assert_rules(&crate::check(&t), &["U14"]);
    // A new config file without an entry, then with its entry.
    let mut t = Tree::real();
    t.set(&format!("{OBS}victoriametrics/extra.json"), "{}");
    assert_rules(&crate::check(&t), &["U14"]);
    let mut t = Tree::real();
    add_installed(
        &mut t,
        "victoriametrics/extra.json",
        "{}",
        "/etc/hl-oms-obs/victoriametrics/extra.json",
        "0644",
    );
    assert_rules(&crate::check(&t), &[]);
    // Not installed: no entry needed.
    let mut t = Tree::real();
    t.set(&format!("{OBS}vmalert/tests/x.test.json"), "{}");
    assert_rules(&crate::check(&t), &[]);
    // A script under bin/ is installed executable, to the library dir.
    for (dst, mode, rules) in [
        ("/usr/local/lib/hl-oms-obs/x.sh", "0755", &[][..]),
        ("/usr/local/lib/hl-oms-obs/x.sh", "0644", &["U14"][..]),
        ("/etc/hl-oms-obs/bin/x.sh", "0755", &["U14"][..]),
    ] {
        let mut t = Tree::real();
        add_installed(&mut t, "bin/x.sh", "#!/bin/sh\n", dst, mode);
        assert_rules(&crate::check(&t), rules);
    }
    // The polkit rule goes to polkitd's directory, nowhere else.
    let polkit = "dst = \"/etc/polkit-1/rules.d/50-hl-oms-watcher-stop.rules\"";
    for (to, rules) in [
        (
            "dst = \"/etc/hl-oms-obs/polkit/50-hl-oms-watcher-stop.rules\"",
            &["U14", "U22"][..],
        ),
        (
            "dst = \"/etc/polkit-1/rules.d/90-other.rules\"",
            &["U14"][..],
        ),
    ] {
        let mut t = Tree::real();
        t.replace(INSTALL, polkit, to);
        assert_rules(&crate::check(&t), rules);
    }
    let mut t = Tree::real();
    t.set(INSTALL, "[[file]]\nsrc = \"x\"\n");
    assert!(
        crate::check(&t)
            .iter()
            .any(|x| x.rule == "U14" && x.text.contains("needs src, dst and mode"))
    );
}

#[test]
fn a_unit_path_without_an_install_dst_fails() {
    let tmpl = "-rule.templates=/etc/hl-oms-obs/vmalert/templates/*.tmpl";
    plant(
        "vmalert-metrics.service",
        "-evaluationInterval=10s",
        &format!("-evaluationInterval=10s {tmpl}"),
        &["U14"],
    );
    plant(
        "md-archiver@.service",
        "Nice=10\n",
        "Nice=10\nEnvironment=HOOK=/usr/local/lib/hl-oms-obs/hook.sh\n",
        &["U14"],
    );
    // Grafana would read another file than the one the check reads (G1
    // pins Grafana's command line too).
    plant(
        "grafana.service",
        "--config /etc/hl-oms-obs/grafana/grafana.ini",
        "--config /etc/hl-oms-obs/grafana/custom.ini",
        &["U14", "G1"],
    );
    // No path is pending: an install entry dropped leaves the unit's path
    // without a dst.
    let mut t = Tree::real();
    t.replace(
        INSTALL,
        "[[file]]\nsrc = \"grafana/grafana.ini\"\ndst = \"/etc/hl-oms-obs/grafana/grafana.ini\"\nmode = \"0644\"\n",
        "",
    );
    let f = crate::check(&t);
    assert!(
        f.iter()
            .any(|x| x.rule == "U14" && x.file == unit("grafana.service")),
        "{f:?}"
    );
    // With a file that the glob matches, the path is covered.
    let mut t = with(
        "vmalert-metrics.service",
        "-evaluationInterval=10s",
        &format!("-evaluationInterval=10s {tmpl}"),
    );
    add_installed(
        &mut t,
        "vmalert/templates/a.tmpl",
        "",
        "/etc/hl-oms-obs/vmalert/templates/a.tmpl",
        "0644",
    );
    let f = crate::check(&t);
    assert!(f.iter().all(|x| x.rule != "U14"), "{f:?}");
    // A glob does not reach into a subdirectory.
    let mut t = with(
        "vmalert-metrics.service",
        "-evaluationInterval=10s",
        &format!("-evaluationInterval=10s {tmpl}"),
    );
    add_installed(
        &mut t,
        "vmalert/templates/sub/a.tmpl",
        "",
        "/etc/hl-oms-obs/vmalert/templates/sub/a.tmpl",
        "0644",
    );
    assert!(crate::check(&t).iter().any(|x| x.rule == "U14"));
}

#[test]
fn stack_units_keep_their_restart_and_sandbox_settings() {
    for (name, from, to) in [
        ("victoriametrics.service", "Restart=on-failure\n", ""),
        (
            "victorialogs.service",
            "Restart=on-failure\n",
            "Restart=on-failure\nRestart=no\n",
        ),
        ("alertmanager.service", "RestartSec=5\n", "RestartSec=60\n"),
        ("grafana.service", "ProtectSystem=strict\n", ""),
        (
            "grafana.service",
            "ProtectSystem=strict\n",
            "ProtectSystem=full\n",
        ),
        ("vmalert-logs.service", "NoNewPrivileges=yes\n", ""),
        (
            "vmalert-metrics.service",
            "ProtectHome=yes\n",
            "ProtectHome=no\n",
        ),
        ("victorialogs.service", "PrivateTmp=yes\n", ""),
        // Each store writes its own directory only; vmalert writes none.
        (
            "victoriametrics.service",
            "ReadWritePaths=/mnt/nvme/observability/victoria-metrics\n",
            "ReadWritePaths=/mnt/nvme\n",
        ),
        (
            "alertmanager.service",
            "ReadWritePaths=/mnt/nvme/observability/alertmanager\n",
            "",
        ),
        (
            "vmalert-metrics.service",
            "PrivateTmp=yes\n",
            "PrivateTmp=yes\nReadWritePaths=/mnt/nvme/lake\n",
        ),
        // A restart of a store must not stop vmalert.
        (
            "vmalert-metrics.service",
            "After=victoriametrics.service",
            "Requires=victoriametrics.service\nAfter=victoriametrics.service",
        ),
        (
            "vmalert-logs.service",
            "After=victoriametrics.service",
            "BindsTo=victorialogs.service\nAfter=victoriametrics.service",
        ),
        (
            "vmalert-logs.service",
            "After=victoriametrics.service",
            "PartOf=victorialogs.service\nAfter=victoriametrics.service",
        ),
    ] {
        plant(name, from, to, &["U18"]);
    }
}

#[test]
fn the_seal_and_archiver_runs_are_bounded() {
    for (name, from, to) in [
        // A oneshot has no start timeout by default: a hung run holds the
        // daily lock, or stops sealing, for good.
        ("md-archiver@.service", "TimeoutStartSec=6h\n", ""),
        ("md-lake-seal@.service", "TimeoutStartSec=6h\n", ""),
        ("crypto-lake-audit@.service", "TimeoutStartSec=6h\n", ""),
        ("oms-export.service", "TimeoutStartSec=6h\n", ""),
        (
            "oms-export.service",
            "TimeoutStartSec=6h\n",
            "TimeoutStartSec=6h\nTimeoutSec=infinity\n",
        ),
        (
            "crypto-lake-audit@.service",
            "TimeoutStartSec=6h\n",
            "TimeoutStartSec=6h\nTimeoutSec=0\n",
        ),
        (
            "md-lake-seal@.service",
            "TimeoutStartSec=6h\n",
            "TimeoutStartSec=6h\nTimeoutSec=infinity\n",
        ),
        (
            "md-archiver@.service",
            "TimeoutStartSec=6h\n",
            "TimeoutStartSec=24h\n",
        ),
        // One topic-day per thread: four threads pass the 4G cap.
        (
            "md-archiver@.service",
            "Environment=THREADS=1\n",
            "Environment=THREADS=4\n",
        ),
        (
            "md-archiver@.service",
            "Environment=THREADS=1\n",
            "Environment=THREADS=1 THREADS=2\n",
        ),
        (
            "md-archiver@.service",
            "--threads ${THREADS}",
            "--threads 4",
        ),
        ("md-archiver@.service", " --threads ${THREADS}", ""),
        // L1 deletion stays off.
        (
            "md-archiver@.service",
            "Environment=RETAIN_ARGS=\n",
            "Environment=RETAIN_ARGS=--retain-l1-days 14\n",
        ),
        (
            "md-archiver@.service",
            "Environment=RETAIN_ARGS=\n",
            "Environment=\"RETAIN_ARGS=--retain-l1-days 14\"\n",
        ),
        (
            "md-archiver@.service",
            "$RETAIN_ARGS",
            "--retain-l1-days=14 $RETAIN_ARGS",
        ),
        // Values from a file the check cannot read.
        (
            "md-archiver@.service",
            "Nice=10\n",
            "Nice=10\nEnvironmentFile=-/etc/default/md-archiver\n",
        ),
        (
            "md-collector@.service",
            "TimeoutStopSec=30\n",
            "TimeoutStopSec=30\nEnvironmentFile=/etc/default/md-collector\n",
        ),
    ] {
        plant(name, from, to, &["U19"]);
    }
}

#[test]
fn stack_units_run_as_hlobs_and_never_as_root() {
    plant(
        "md-collector@.service",
        "Type=notify\n",
        "Type=notify\nUser=root\n",
        &["U15"],
    );
    plant(
        "md-archiver@.service",
        "Type=oneshot\n",
        "Type=oneshot\nUser=root\n",
        &["U15"],
    );
    for name in LAKE_WRITERS {
        plant(name, "User=hllake\n", "", &["U15"]);
        plant(name, "User=hllake\n", "User=hlobs\n", &["U15"]);
        plant(name, "Group=hllake\n", "", &["U15"]);
    }
    for name in [ARCHIVER, AUDIT] {
        plant(name, &format!("ExecStartPre={LOCK_FILE}\n"), "", &["U15"]);
    }
    plant("grafana.service", "User=hlobs\n", "", &["U15"]);
    plant(
        "victoriametrics.service",
        "User=hlobs\n",
        "User=nobody\n",
        &["U15"],
    );
}

#[test]
fn sizes_and_globs_read_as_systemd_and_vmalert_do() {
    assert_eq!(size("512M"), Some(512 << 20));
    assert_eq!(size("1G"), size("1024M"));
    assert_eq!(size("4096"), Some(4096));
    assert_eq!(size("2K"), Some(2048));
    for bad in ["infinity", "", "M", "1.5G", "50%", "-1G", "1T"] {
        assert_eq!(size(bad), None, "{bad}");
    }
    assert!(glob("/a/*.json", "/a/x.json"));
    assert!(glob("/a/*.json", "/a/.json"));
    assert!(!glob("/a/*.json", "/a/b/x.json"));
    assert!(!glob("/a/*.json", "/a/x.yaml"));
    assert!(glob("/a/x", "/a/x"));
}

#[test]
fn the_audit_unit_can_write_its_verify_results() {
    let audit = "crypto-lake-audit@.service";
    let rw = "ReadWritePaths=/mnt/nvme/lake/crypto/l0/_verify /mnt/nvme/lake/crypto/audit\n";
    for to in [
        // verify could not write its result inside the read-only l0.
        "ReadWritePaths=/mnt/nvme/lake/crypto/audit\n",
        // The auditor could not write its result.
        "ReadWritePaths=/mnt/nvme/lake/crypto/l0/_verify\n",
        "",
        // Wider than the two directories the runs write.
        "ReadWritePaths=/mnt/nvme/lake\n",
        "ReadWritePaths=/mnt/nvme/lake/crypto/l0/_verify /mnt/nvme/lake/crypto/audit\nReadWritePaths=/mnt/nvme/lake/crypto/l1\n",
    ] {
        plant(audit, rw, to, &["U16"]);
    }
    // The read-only lines are exact too: L1 stays read-only.
    plant(
        audit,
        "ReadOnlyPaths=/mnt/nvme/lake/crypto/l0 /mnt/nvme/lake/crypto/l1\n",
        "ReadOnlyPaths=/mnt/nvme/lake/crypto/l0\n",
        &["U16"],
    );
    // Any unit that runs md-lake verify under a read-only l0, or a parent of
    // it, needs the _verify directory (the general rule, not the audit
    // unit's pinned lines).
    let verify = |extra: &str| {
        format!(
            "[Unit]\nDescription=x\n\n[Service]\nType=simple\nMemoryMax=1G\n{extra}ExecStart=/usr/local/bin/md-lake verify --venue %i --lake /mnt/nvme/lake --date 2026-12-01 --json\n"
        )
    };
    for (extra, rules) in [
        ("ReadOnlyPaths=/mnt/nvme/lake\n", &["U16"][..]),
        ("ReadOnlyPaths=-/mnt/nvme/lake/crypto/l0\n", &["U16"][..]),
        ("ReadOnlyPaths=/mnt\n", &["U16"][..]),
        // ProtectSystem=strict makes the whole file system read-only.
        ("ProtectSystem=strict\n", &["U16"][..]),
        (
            "ReadOnlyPaths=/mnt/nvme/lake\nReadWritePaths=/mnt/nvme/lake/crypto/l0/_verify\n",
            &[][..],
        ),
        // Nothing read-only: nothing to open up.
        ("", &[][..]),
        ("ReadOnlyPaths=/mnt/nvme/lake/crypto/l1\n", &[][..]),
    ] {
        let mut t = Tree::real();
        add_installed(
            &mut t,
            "systemd/md-lake-verify@.service",
            &verify(extra),
            "/etc/systemd/system/md-lake-verify@.service",
            "0644",
        );
        let f = crate::check(&t);
        assert_rules(&f, rules);
    }
    // Another unit that runs the audit script needs the audit directory
    // too, not only the audit unit's pinned lines.
    let script = |rw: &str| {
        format!(
            "[Unit]\nDescription=x\n\n[Service]\nType=simple\nMemoryMax=1G\nReadOnlyPaths=/mnt/nvme/lake/crypto/l0\n{rw}ExecStart=/usr/local/lib/hl-oms-obs/crypto-lake-audit.sh %i\n"
        )
    };
    for (rw, rules) in [
        (
            "ReadWritePaths=/mnt/nvme/lake/crypto/l0/_verify\n",
            &["U16"][..],
        ),
        (
            "ReadWritePaths=/mnt/nvme/lake/crypto/l0/_verify /mnt/nvme/lake/crypto/audit\n",
            &[][..],
        ),
    ] {
        let mut t = Tree::real();
        add_installed(
            &mut t,
            "systemd/lake-audit-copy@.service",
            &script(rw),
            "/etc/systemd/system/lake-audit-copy@.service",
            "0644",
        );
        let f = crate::check(&t);
        assert_rules(&f, rules);
    }
    // The script reads and writes $LAKE: the lake the two path lines name.
    let lake = "Environment=LAKE=/mnt/nvme/lake\n";
    for to in [
        "Environment=LAKE=/mnt/nvme/other\n",
        "Environment=LAKE=/mnt/nvme/lake\nEnvironment=LAKE=/mnt/nvme/other\n",
    ] {
        plant(audit, lake, to, &["U16"]);
    }
}

#[test]
fn the_audit_script_keeps_its_verify_rules() {
    // The lines that decide which dates are verified again and what the
    // unit's status says (D4); each change below once passed every test.
    let script = format!("{OBS}bin/crypto-lake-audit.sh");
    let touch = "\tif ! touch \"$stamp.new\"; then\n\t\techo \"crypto-lake-audit: cannot write $stamp.new\" >&2\n\t\tverify_failed=1\n\t\tcontinue\n\tfi\n";
    let verify = "\tif \"$MD_LAKE\" verify --venue \"$venue\" --lake \"$LAKE\" --date \"$d\" --json >/dev/null; then\n";
    for (from, to) in [
        // mtime instead of ctime: a renamed file is missed.
        ("-cnewer \"$stamp\"", "-newer \"$stamp\""),
        // A shorter window than the day seal's look-back.
        ("\"$i\" -le 9", "\"$i\" -le 2"),
        // Coarse timestamps: a file sealed in the same second as the stamp.
        ("\tsleep 1\n", ""),
        // The stamp taken after verify listed the files (the race).
        (
            &format!("{touch}\tsleep 1\n{verify}"),
            &format!("\tsleep 1\n{verify}{touch}"),
        ),
        // A failed verify replaces the stamp.
        (
            "\t\trm -f \"$stamp.new\"\n",
            "\t\tmv -f \"$stamp.new\" \"$stamp\"\n",
        ),
        // The new stamp removed before verify: mv then fails every day.
        ("\tsleep 1\n", "\tsleep 1\n\trm -f \"$stamp.new\"\n"),
        // A failed verify leaves the unit green.
        ("\texit 5\n", "\texit 0\n"),
        // The same for a failed value check, and a check that never runs.
        ("\texit 6\n", "\texit 0\n"),
        ("|| values_failed=1\n", "|| true\n"),
        ("--proto =https", "--proto =http"),
        (
            "--state \"$STATE_DIRECTORY/values-$venue.json",
            "--state \"$STATE_DIRECTORY/../../../mnt/nvme/lake/values.json",
        ),
        // The same for the SLIs.
        ("\texit 7\n", "\texit 0\n"),
        ("|| sli_failed=1\n", "|| true\n"),
        ("/sli-$venue.json", "/../../../mnt/nvme/lake/sli.json"),
        // A stamp from the future hides the files sealed since.
        ("-newermt \"@$now\"", "-newermt \"@0\""),
        // Pushes off loopback.
        (
            "/audit-$venue.json\" --vm-url http://127.0.0.1:8428",
            "/audit-$venue.json\" --vm-url http://10.0.0.1:8428",
        ),
        (
            "/audit-$venue.json\" --vm-url http://127.0.0.1:8428",
            "/audit-$venue.json\" --vm-url http://127.0.0.1:8428 --vm-url http://10.0.0.1:8428",
        ),
        (
            "/audit-$venue.json\" --vm-url http://127.0.0.1:8428",
            "/audit-$venue.json\" --vm-url http://127.0.0.1:84280",
        ),
    ] {
        let mut t = Tree::real();
        t.replace(&script, from, to);
        let f = crate::check(&t);
        assert_rules(&f, &["U12"]);
    }
}

#[test]
fn the_audit_never_points_at_the_kr_checkouts() {
    let audit = "crypto-lake-audit@.service";
    let script = format!("{OBS}bin/crypto-lake-audit.sh");
    let kr = "/mnt/nvme/gitproject/quant-data-platform";
    // The KR pipeline's checkouts, in the unit or any other deploy file.
    for to in [
        format!("Environment=QDP_CHECKOUT={kr}\n"),
        format!("Environment=QDP_CHECKOUT={kr}-official\n"),
    ] {
        plant(
            audit,
            "Environment=QDP_CHECKOUT=/opt/qdp-crypto\n",
            &to,
            &["U12"],
        );
    }
    let mut t = Tree::real();
    t.replace(&script, "venue=$1\n", &format!("venue=$1\ncd {kr}/x\n"));
    assert_rules(&crate::check(&t), &["U12"]);
    // A comment counts too: the path is not written anywhere under deploy/.
    plant(
        "md-archiver@.timer",
        "Persistent=true\n",
        &format!("Persistent=true\n# not {kr}\n"),
        &["U12"],
    );
    // The state file stays outside the lake: the unit's state directory, the
    // instance's venue.
    let state = "--state \"$STATE_DIRECTORY/audit-$venue.json\"";
    for (from, to) in [
        (state, "--state \"$LAKE/crypto/audit-$venue.json\""),
        (state, "--state \"$STATE_DIRECTORY/audit.json\""),
        (state, "--state=\"$STATE_DIRECTORY/audit-$venue.json\""),
        (state, ""),
        ("venue=$1\n", "venue=${1:-bybit}\n"),
        ("venue=$1\n", "venue=$1\nvenue=bybit\n"),
        ("venue=$1\n", "venue=$1\nSTATE_DIRECTORY=/mnt/nvme/lake\n"),
    ] {
        let mut t = Tree::real();
        t.replace(&script, from, to);
        let f = crate::check(&t);
        assert_rules(&f, &["U12"]);
    }
    plant(audit, "StateDirectory=qdp-crypto-audit\n", "", &["U12"]);
    plant(
        audit,
        "StateDirectory=qdp-crypto-audit\n",
        "StateDirectory=qdp-crypto-audit\nEnvironment=STATE_DIRECTORY=/mnt/nvme/lake/state\n",
        &["U12"],
    );
    plant(
        audit,
        "StateDirectory=qdp-crypto-audit\n",
        "StateDirectory=other\n",
        &["U12"],
    );
    // The script itself gone: U12 cannot see the state path, U14 its file.
    let mut t = Tree::real();
    t.remove(&script);
    assert_rules(&crate::check(&t), &["U12", "U14"]);
}

#[test]
fn an_exec_line_with_shell_substitution_fails() {
    let audit = "crypto-lake-audit@.service";
    let script = "/usr/local/lib/hl-oms-obs/crypto-lake-audit.sh %i";
    // systemd runs no shell: $( and backticks reach the program as text.
    for to in [
        "/usr/local/lib/hl-oms-obs/crypto-lake-audit.sh $(date +%%F)",
        "/usr/local/lib/hl-oms-obs/crypto-lake-audit.sh `date`",
        // A specifier other than %i, %I, %n and %% is expanded or refused.
        "/usr/local/lib/hl-oms-obs/crypto-lake-audit.sh %h",
        "/usr/local/lib/hl-oms-obs/crypto-lake-audit.sh %i %",
        "/usr/local/lib/hl-oms-obs/crypto-lake-audit.sh 100%",
    ] {
        plant(audit, script, to, &["U17"]);
    }
    plant(
        "md-archiver@.service",
        "Nice=10\n",
        "Nice=10\nExecStopPost=/bin/echo $(id -u)\n",
        &["U17"],
    );
    plant(
        "victoriametrics.service",
        "-retentionPeriod=1y",
        "-retentionPeriod=1y -x=%t",
        &["U17"],
    );
    // %%, %i, %I and %n pass.
    plant(
        audit,
        script,
        "/usr/local/lib/hl-oms-obs/crypto-lake-audit.sh %i %I %n 100%%",
        &[],
    );
    // Outside Exec* lines the rule does not apply.
    plant(
        audit,
        "Description=Lake verify and qdp audit for %i\n",
        "Description=Lake verify and qdp audit for %i on %H\n",
        &[],
    );
}

#[test]
fn the_audit_script_is_installed_executable() {
    let dst = "dst = \"/usr/local/lib/hl-oms-obs/crypto-lake-audit.sh\"";
    for (from, to) in [
        (
            &format!("{dst}\nmode = \"0755\""),
            &format!("{dst}\nmode = \"0644\"")[..],
        ),
        (
            &dst.to_string(),
            "dst = \"/etc/hl-oms-obs/bin/crypto-lake-audit.sh\"",
        ),
        // The unit's ExecStart path then has no dst either.
        (
            &dst.to_string(),
            "dst = \"/usr/local/lib/hl-oms-obs/audit.sh\"",
        ),
    ] {
        let mut t = Tree::real();
        t.replace(INSTALL, from, to);
        assert_rules(&crate::check(&t), &["U14"]);
    }
    // Run by sh: the first line says so.
    let script = format!("{OBS}bin/crypto-lake-audit.sh");
    for first in ["#!/bin/bash\n", "#!/usr/bin/env sh\n", "\n"] {
        let mut t = Tree::real();
        t.replace(&script, "#!/bin/sh\n", first);
        assert_rules(&crate::check(&t), &["P1"]);
    }
}

#[test]
fn an_oms_node_unit_that_restarts_fails() {
    let oms = "oms-node.service";
    for v in [
        "on-failure",
        "always",
        "on-abnormal",
        "on-abort",
        "on-watchdog",
        "on-success",
        "yes",
    ] {
        plant(oms, "Restart=no\n", &format!("Restart={v}\n"), &["U20"]);
    }
    // Missing, or given twice: systemd's default is no, but the check reads
    // one line.
    plant(oms, "Restart=no\n", "", &["U20"]);
    plant(oms, "Restart=no\n", "Restart=no\nRestart=no\n", &["U20"]);
    // Each key that could bring a stopped OMS back, in any section.
    for extra in [
        "RestartSec=5\n",
        "RestartPreventExitStatus=2\n",
        "RestartForceExitStatus=1\n",
        "RestartSteps=3\n",
        "RestartMaxDelaySec=60\n",
        "WatchdogSec=30s\n",
    ] {
        plant(oms, "Restart=no\n", &format!("Restart=no\n{extra}"), &["U20"]);
    }
    for extra in [
        "OnFailure=x.service\n",
        "OnSuccess=x.service\n",
        "Upholds=x.service\n",
    ] {
        plant(
            oms,
            "Wants=network-online.target\n",
            &format!("Wants=network-online.target\n{extra}"),
            &["U20"],
        );
    }
    // An [Install] section: the unit could be enabled and start at boot.
    plant(
        oms,
        "TimeoutStopSec=60\n",
        "TimeoutStopSec=60\n\n[Install]\nWantedBy=multi-user.target\n",
        &["U20"],
    );
    plant(oms, "Type=simple\n", "Type=notify\n", &["U20"]);
    // A command line that brings it back: after a stop, or a shell loop
    // around the binary under Restart=no.
    let exec = "ExecStart=/usr/local/bin/oms-node run --config /etc/hl-oms/oms-node.toml\n";
    for extra in [
        "ExecStopPost=+/usr/bin/systemctl --no-block start oms-node.service\n",
        "ExecStartPre=/bin/true\n",
        "ExecStart=/usr/local/bin/oms-node run --config /etc/hl-oms/oms-node.toml\n",
    ] {
        plant(oms, exec, &format!("{exec}{extra}"), &["U20"]);
    }
    plant(
        oms,
        exec,
        "ExecStart=/bin/sh -c 'while true; do /usr/local/bin/oms-node run --config /etc/hl-oms/oms-node.toml; sleep 5; done'\n",
        &["U20"],
    );
    plant(
        oms,
        exec,
        "ExecStart=/usr/local/bin/oms-node run --config /etc/hl-oms/other.toml\n",
        &["U20"],
    );
    // The unit itself gone.
    let mut t = Tree::real();
    t.remove(&unit(oms));
    let f = crate::check(&t);
    assert!(
        f.iter()
            .any(|x| x.rule == "U20" && x.file == unit(oms) && x.text == "missing"),
        "{f:?}"
    );
}

#[test]
fn no_unit_can_start_the_oms_node() {
    let projector = "oms-projector.service";
    let after = "After=network-online.target oms-node.service victoriametrics.service victorialogs.service\n";
    for extra in [
        "Wants=oms-node.service\n",
        "Requires=oms-node.service\n",
        "Requisite=oms-node.service\n",
        "BindsTo=oms-node.service\n",
        "Upholds=oms-node.service\n",
        "PropagatesReloadTo=oms-node.service\n",
        // Without the suffix systemctl still finds it.
        "Wants=oms-node\n",
    ] {
        plant(projector, after, &format!("{after}{extra}"), &["U20"]);
    }
    // A command that starts it, and an [Install] line that pulls it in.
    plant(
        projector,
        "RestartSec=10\n",
        "RestartSec=10\nExecStartPost=/usr/bin/systemctl start oms-node.service\n",
        &["U20"],
    );
    plant(
        projector,
        "WantedBy=multi-user.target\n",
        "WantedBy=multi-user.target\nAlso=oms-node.service\n",
        &["U20"],
    );
    // The watcher too: ordering only.
    plant(
        "watcher.service",
        "Wants=network-online.target\n",
        "Wants=network-online.target oms-node.service\n",
        &["U20"],
    );
    // A timer that names it (U2 also refuses Unit= in any timer).
    plant(
        "oms-export.timer",
        "Persistent=true\n",
        "Persistent=true\nUnit=oms-node.service\n",
        &["U2", "U20"],
    );
    // Ordering is allowed, before as after.
    plant(
        projector,
        after,
        &format!("{after}Before=oms-node.service\n"),
        &[],
    );
    // A timer of its own name starts it without naming it: U2 and U5 accept
    // it, U20 does not.
    let mut t = Tree::real();
    add_installed(
        &mut t,
        "systemd/oms-node.timer",
        "[Unit]\nDescription=x\n\n[Timer]\nOnBootSec=1min\n\n[Install]\nWantedBy=timers.target\n",
        "/etc/systemd/system/oms-node.timer",
        "0644",
    );
    assert_rules(&crate::check(&t), &["U20"]);
    // A socket or path unit of that name is no kind P1 reads (and has no
    // install entry).
    for name in ["oms-node.socket", "oms-node.path"] {
        let mut t = Tree::real();
        t.set(&unit(name), "[Socket]\nListenStream=/run/x.sock\n");
        assert_rules(&crate::check(&t), &["P1", "U14", "U20"]);
    }
}

#[test]
fn the_watcher_restarts_but_never_follows_the_oms() {
    let w = "watcher.service";
    let wants = "Wants=network-online.target\n";
    // A stop of the OMS must not stop the watcher: its kill loop runs after.
    for key in [
        "Requires",
        "Requisite",
        "BindsTo",
        "PartOf",
        "Upholds",
        "Conflicts",
        "PropagatesStopTo",
        "StopPropagatedFrom",
        "JoinsNamespaceOf",
    ] {
        plant(w, wants, &format!("{wants}{key}=x.service\n"), &["U21"]);
    }
    plant(
        w,
        wants,
        &format!("{wants}BindsTo=oms-node.service\n"),
        &["U20", "U21"],
    );
    for (from, to) in [
        ("Restart=on-failure\n", "Restart=always\n"),
        ("Restart=on-failure\n", ""),
        ("Restart=on-failure\n", "Restart=on-failure\nRestart=no\n"),
        ("RestartSec=5\n", "RestartSec=0\n"),
        // A refused start would repeat its P1 at every restart.
        ("RestartPreventExitStatus=2\n", ""),
        ("RestartPreventExitStatus=2\n", "RestartPreventExitStatus=3\n"),
        // Not ordered after the OMS: at shutdown it would not stop first.
        (
            "After=network-online.target oms-node.service\n",
            "After=network-online.target\n",
        ),
        // Not started at boot: no boot kill of the orders a dead OMS left.
        ("WantedBy=multi-user.target\n", ""),
        ("WantedBy=multi-user.target\n", "WantedBy=default.target\n"),
        // Another configuration, or a second command line.
        (
            "ExecStart=/usr/local/bin/watcher --config /etc/hl-oms/watcher.toml\n",
            "ExecStart=/usr/local/bin/watcher --config /etc/hl-oms/other.toml\n",
        ),
        ("RestartSec=5\n", "RestartSec=5\nExecStartPre=/bin/false\n"),
        // A start limit it can reach: the second crash in 10 min leaves it
        // down for good.
        (
            "RestartSec=5\n",
            "RestartSec=5\nStartLimitIntervalSec=600\nStartLimitBurst=1\n",
        ),
        ("RestartSec=5\n", "RestartSec=5\nStartLimitBurst=1\n"),
        (wants, "Wants=network-online.target\nStartLimitIntervalSec=600\n"),
        ("RestartSec=5\n", "RestartSec=5\nStartLimitInterval=600\n"),
        // A panic or an OOM kill counted as a clean exit: no restart.
        (
            "RestartSec=5\n",
            "RestartSec=5\nSuccessExitStatus=1 101 SIGABRT SIGKILL\n",
        ),
        ("RestartSec=5\n", "RestartSec=5\nRestartForceExitStatus=2\n"),
    ] {
        plant(w, from, to, &["U21"]);
    }
    // Another unit that stops the watcher: no W1-W5 and no boot kill.
    let projector = "oms-projector.service";
    let after = "After=network-online.target oms-node.service victoriametrics.service victorialogs.service\n";
    for extra in [
        "Conflicts=watcher.service\n",
        "Conflicts=watcher\n",
        "PropagatesStopTo=watcher.service\n",
    ] {
        plant(projector, after, &format!("{after}{extra}"), &["U20"]);
    }
    plant(
        projector,
        "RestartSec=10\n",
        "RestartSec=10\nExecStartPost=/usr/bin/systemctl stop watcher.service\n",
        &["U20"],
    );
    plant(
        "oms-node.service",
        "Wants=network-online.target\n",
        "Wants=network-online.target\nConflicts=watcher.service\n",
        &["U20"],
    );
    // Ordering is allowed.
    plant(
        projector,
        after,
        &format!("{after}Before=watcher.service\n"),
        &[],
    );
}

#[test]
fn the_oms_and_watcher_share_one_user() {
    // admin.sock and monitor.sock accept the OMS's own uid only.
    plant("watcher.service", "User=hloms\n", "User=hlwatch\n", &["U22"]);
    plant("watcher.service", "Group=hloms\n", "Group=hlwatch\n", &["U22"]);
    plant("watcher.service", "User=hloms\n", "", &["U22"]);
    plant("oms-node.service", "User=hloms\n", "User=oms\n", &["U22"]);
    // Both moved to another user together: the polkit rule names hloms.
    let mut t = with("oms-node.service", "User=hloms\n", "User=oms\n");
    t.replace(&unit("watcher.service"), "User=hloms\n", "User=oms\n");
    assert_rules(&crate::check(&t), &["U22"]);
    // New journal files must stay readable by the projector's group.
    plant("oms-node.service", "UMask=0027\n", "UMask=0077\n", &["U22"]);
    plant("oms-node.service", "UMask=0027\n", "", &["U22"]);
    plant(
        "oms-projector.service",
        "User=hlobs\n",
        "User=hloms\n",
        &["U22"],
    );
    plant(
        "oms-projector.service",
        "SupplementaryGroups=hloms\n",
        "",
        &["U22"],
    );
    // The export runs as root: it reads the journal of hloms.
    plant(
        "oms-export.service",
        "Type=oneshot\n",
        "Type=oneshot\nUser=hloms\n",
        &["U22"],
    );
}

#[test]
fn the_stop_permission_names_only_the_oms_unit_and_stop() {
    let rule = format!("{OBS}polkit/50-hl-oms-watcher-stop.rules");
    for (from, to) in [
        ("== \"stop\"", "== \"start\""),
        ("== \"oms-node.service\"", "== \"grafana.service\""),
        ("        subject.user == \"hloms\" &&\n", ""),
        ("        action.lookup(\"verb\") == \"stop\") {", "        true) {"),
        ("polkit.Result.YES", "polkit.Result.AUTH_ADMIN"),
        ("== \"hloms\"", "!= \"root\""),
    ] {
        let mut t = Tree::real();
        t.replace(&rule, from, to);
        assert_rules(&crate::check(&t), &["U22"]);
    }
    // Only whitespace inside lines, or blank lines, differ: the same rule.
    let mut t = Tree::real();
    t.replace(&rule, "    if (action.id", "\tif  (action.id");
    t.replace(&rule, "polkit.addRule", "\npolkit.addRule");
    assert_rules(&crate::check(&t), &[]);
    // One line: the first line's `//` comment then holds the whole rule, and
    // polkitd loads a file that grants nothing.
    let mut t = Tree::real();
    let one = t.files[&rule].replace('\n', " ");
    t.set(&rule, &one);
    assert_rules(&crate::check(&t), &["U22"]);
    // A line split after `return`: the rule returns nothing.
    let mut t = Tree::real();
    t.replace(&rule, "return polkit", "return\n        polkit");
    assert_rules(&crate::check(&t), &["U22"]);
    // A second rule file, with its install entry.
    let mut t = Tree::real();
    let text = t.files[&rule].clone();
    add_installed(
        &mut t,
        "polkit/60-other.rules",
        &text,
        "/etc/polkit-1/rules.d/60-other.rules",
        "0644",
    );
    assert_rules(&crate::check(&t), &["U22"]);
    // None at all: U14 misses its src, U22 the rule.
    let mut t = Tree::real();
    t.remove(&rule);
    assert_rules(&crate::check(&t), &["U14", "U22"]);
}

const JOURNAL_UNITS: &[&str] = &[
    "oms-node.service",
    "watcher.service",
    "oms-projector.service",
    "oms-export.service",
];

#[test]
fn the_oms_units_refuse_an_unmounted_journal() {
    let assert = "AssertPathIsMountPoint=/mnt/nvme/hl-oms-journal\n";
    for &name in JOURNAL_UNITS {
        // Without the assert a missing mount leaves a plain directory: a new,
        // empty journal beside the real one.
        plant(name, assert, "", &["U23"]);
        plant(
            name,
            assert,
            "ConditionPathIsMountPoint=/mnt/nvme/hl-oms-journal\n",
            &["U23"],
        );
        plant(
            name,
            assert,
            "AssertPathIsMountPoint=/mnt/nvme\n",
            &["U23"],
        );
    }
    for name in ["oms-node.service", "watcher.service", "oms-projector.service"] {
        plant(name, "RequiresMountsFor=/mnt/nvme/hl-oms-journal\n", "", &["U23"]);
    }
    plant(
        "oms-export.service",
        "RequiresMountsFor=/mnt/nvme/hl-oms-journal /mnt/nvme/lake\n",
        "RequiresMountsFor=/mnt/nvme/lake\n",
        &["U23"],
    );
    // Only the OMS writes the data directory.
    let rw = "ReadWritePaths=/mnt/nvme/hl-oms-journal/data\n";
    plant("oms-node.service", rw, "", &["U23"]);
    plant(
        "oms-node.service",
        rw,
        "ReadWritePaths=/mnt/nvme/hl-oms-journal\n",
        &["U23"],
    );
    let ro = "ReadOnlyPaths=/mnt/nvme/hl-oms-journal/data\n";
    for name in ["watcher.service", "oms-projector.service", "oms-export.service"] {
        plant(name, ro, "", &["U23"]);
    }
    for extra in [
        "ReadWritePaths=/mnt/nvme/hl-oms-journal/data\n",
        "ReadWritePaths=/mnt/nvme/hl-oms-journal\n",
        "ReadWritePaths=-/mnt/nvme/hl-oms-journal/data/snapshots/\n",
    ] {
        plant("watcher.service", ro, &format!("{ro}{extra}"), &["U23"]);
        plant("oms-projector.service", ro, &format!("{ro}{extra}"), &["U23"]);
    }
}

#[test]
fn the_kill_marker_directory_is_persistent() {
    for name in ["oms-node.service", "watcher.service"] {
        plant(name, "StateDirectory=hl-oms\n", "", &["U23"]);
        plant(
            name,
            "StateDirectoryMode=0700\n",
            "StateDirectoryMode=0755\n",
            &["U23"],
        );
        // A runtime directory is tmpfs: a kill would vanish at the next boot.
        plant(
            name,
            "StateDirectory=hl-oms\n",
            "RuntimeDirectory=hl-oms\n",
            &["U23"],
        );
    }
    plant(
        "oms-projector.service",
        "StateDirectory=oms-projector\n",
        "StateDirectory=oms-projector\nRuntimeDirectory=x hl-oms\n",
        &["U23"],
    );
}

#[test]
fn the_projector_can_read_proc_locks() {
    let p = "oms-projector.service";
    plant(
        p,
        "StateDirectory=oms-projector\n",
        "StateDirectory=oms-projector\nProcSubset=pid\n",
        &["U23"],
    );
    plant(p, "StateDirectory=oms-projector\n", "", &["U23"]);
    plant(
        p,
        "StateDirectory=oms-projector\n",
        "StateDirectory=hl-oms\n",
        &["U23"],
    );
}

#[test]
fn the_export_can_take_the_daily_lock() {
    let e = "oms-export.service";
    let rw = "ReadWritePaths=/mnt/nvme/lake/crypto/trading /run/lock\n";
    for to in [
        // flock cannot create the lock file on a read-only /run.
        "ReadWritePaths=/mnt/nvme/lake/crypto/trading\n",
        // The export writes the trading subtree of the lake only.
        "ReadWritePaths=/mnt/nvme/lake /run/lock\n",
        "ReadWritePaths=/run/lock\n",
        "ReadWritePaths=/mnt/nvme/lake/crypto/trading\nReadWritePaths=/run/lock\n",
        "ReadWritePaths=/mnt/nvme/lake/crypto/trading /run/lock /mnt/nvme/lake/crypto/l1\n",
    ] {
        plant(e, rw, to, &["U23"]);
    }
    plant(
        e,
        rw,
        "ReadWritePaths=/run/lock /mnt/nvme/lake/crypto/trading\n",
        &[],
    );
    // The general rule: any unit that takes a lock under /run/lock with a
    // read-only file system.
    let lock = |extra: &str| {
        format!(
            "[Unit]\nDescription=x\n\n[Service]\nType=simple\nMemoryMax=1G\nProtectSystem=strict\n{extra}ExecStart=/usr/bin/flock /run/lock/x.lock /bin/true\n"
        )
    };
    for (extra, rules) in [
        ("", &["U23"][..]),
        ("ReadWritePaths=/var/lib/x\n", &["U23"][..]),
        ("ReadWritePaths=/run/lock\n", &[][..]),
    ] {
        let mut t = Tree::real();
        add_installed(
            &mut t,
            "systemd/x.service",
            &lock(extra),
            "/etc/systemd/system/x.service",
            "0644",
        );
        assert_rules(&crate::check(&t), rules);
    }
}

#[test]
fn the_oms_units_are_sandboxed() {
    for &name in JOURNAL_UNITS {
        for (from, to) in [
            ("NoNewPrivileges=yes\n", ""),
            ("ProtectSystem=strict\n", "ProtectSystem=full\n"),
            ("ProtectHome=yes\n", "ProtectHome=read-only\n"),
            ("PrivateTmp=yes\n", ""),
        ] {
            plant(name, from, to, &["U24"]);
        }
    }
    // Both hold a Bybit API secret: no core dump of an abort.
    for name in ["oms-node.service", "watcher.service"] {
        plant(name, "LimitCORE=0\n", "", &["U24"]);
        plant(name, "LimitCORE=0\n", "LimitCORE=infinity\n", &["U24"]);
    }
    plant(
        "oms-node.service",
        "TimeoutStopSec=60\n",
        "TimeoutStopSec=10\n",
        &["U24"],
    );
    plant(
        "watcher.service",
        "TimeoutStopSec=30\n",
        "TimeoutStopSec=90\n",
        &["U24"],
    );
    plant("oms-projector.service", "Slice=trading.slice\n", "", &["U24"]);
    // The export's 4G is the daily-job cap, not a trading reservation.
    plant(
        "oms-export.service",
        "Nice=10\n",
        "Nice=10\nSlice=trading.slice\n",
        &["U24"],
    );
}

#[test]
fn the_relay_listens_on_its_one_loopback_address() {
    for to in [
        "--listen 0.0.0.0:18081",
        "--listen 127.0.0.1:18082",
        "--listen=127.0.0.1:18081 --listen 127.0.0.1:18082",
        "--listen 127.0.0.1:18081 -listen=0.0.0.0:1",
        "--other",
    ] {
        plant(RELAY, "--listen 127.0.0.1:18081", to, &["U8"]);
    }
    // Another spelling of the same address passes.
    plant(
        RELAY,
        "--listen 127.0.0.1:18081",
        "--listen=127.0.0.1:18081",
        &[],
    );
    // A `--listen` off loopback in any other unit fails too.
    plant(
        "victoriametrics.service",
        "-httpListenAddr=127.0.0.1:8428",
        "-httpListenAddr=127.0.0.1:8428 --listen=0.0.0.0:1",
        &["U8"],
    );
}

#[test]
fn the_relay_is_a_stack_unit_with_its_design_cap() {
    plant(RELAY, "MemoryMax=50M\n", "MemoryMax=100M\n", &["U6"]);
    plant(RELAY, "User=hlobs\n", "", &["U15"]);
    for (from, to) in [
        ("Restart=on-failure\n", "Restart=always\n"),
        ("RestartSec=5\n", ""),
        ("NoNewPrivileges=yes\n", ""),
        ("ProtectSystem=strict\n", "ProtectSystem=full\n"),
        ("ProtectHome=yes\n", ""),
        ("PrivateTmp=yes\n", ""),
        // It writes nowhere.
        (
            "PrivateTmp=yes\n",
            "PrivateTmp=yes\nReadWritePaths=/mnt/nvme/observability\n",
        ),
        (
            "After=network.target\n",
            "After=network.target\nPartOf=alertmanager.service\n",
        ),
    ] {
        plant(RELAY, from, to, &["U18"]);
    }
    let mut t = Tree::real();
    t.remove(&unit(RELAY));
    let f = crate::check(&t);
    for rule in ["U6", "U8", "U18"] {
        assert!(
            f.iter()
                .any(|x| x.rule == rule && x.file == unit(RELAY) && x.text == "missing"),
            "{rule}: {f:?}"
        );
    }
}

#[test]
fn the_relay_binary_is_in_the_install_map() {
    let entry = "[[binary]]\npackage = \"tg-relay\"\ndst = \"/usr/local/bin/tg-relay\"\nmode = \"0755\"\n";
    for to in [
        // Gone: the relay unit runs a program that nothing installs.
        String::new(),
        entry.replace("/usr/local/bin/tg-relay", "/usr/local/lib/hl-oms-obs/tg-relay"),
        entry.replace("\"0755\"", "\"0644\""),
        entry.replace("package = \"tg-relay\"\n", ""),
        entry.replace("\"tg-relay\"", "\"tg-relay2\""),
        // Given twice.
        format!("{entry}\n{entry}"),
        // An entry that does not read.
        format!("{entry}\n[[binary]]\npackage = 1\ndst = \"/usr/local/bin/x\"\nmode = \"0755\"\n"),
        // A binary that no unit runs.
        format!(
            "{entry}\n{}",
            entry.replace("tg-relay", "oms-export")
        ),
    ] {
        let mut t = Tree::real();
        t.replace(INSTALL, entry, &to);
        assert_rules(&crate::check(&t), &["U14"]);
    }
    // The unit runs another path than the map's.
    plant(
        RELAY,
        "ExecStart=/usr/local/bin/tg-relay ",
        "ExecStart=/usr/local/bin/tg-relay-old ",
        &["U14"],
    );
    plant(
        RELAY,
        "ExecStart=/usr/local/bin/tg-relay ",
        "ExecStart=/usr/bin/env /usr/local/bin/tg-relay ",
        &["U14"],
    );
}

#[test]
fn each_daily_job_names_the_two_handlers_once_with_its_full_name() {
    let both = "OnFailure=daily-job-alert@%n.service\nOnSuccess=daily-job-resolve@%n.service\n";
    for job in ALERTED_JOBS {
        for (from, to) in [
            // Removed.
            ("OnFailure=daily-job-alert@%n.service\n", ""),
            ("OnSuccess=daily-job-resolve@%n.service\n", ""),
            // Twice: the same handler would post twice.
            (
                "OnFailure=daily-job-alert@%n.service\n",
                "OnFailure=daily-job-alert@%n.service\nOnFailure=daily-job-alert@%n.service\n",
            ),
            (
                "OnSuccess=daily-job-resolve@%n.service\n",
                "OnSuccess=daily-job-resolve@%n.service other.service\n",
            ),
            // Another instance: the handler would refuse it or name the
            // wrong unit.
            (
                "OnFailure=daily-job-alert@%n.service\n",
                "OnFailure=daily-job-alert@%i.service\n",
            ),
            (
                "OnSuccess=daily-job-resolve@%n.service\n",
                "OnSuccess=daily-job-resolve@%p.service\n",
            ),
            // Swapped: a failure would resolve the alert.
            (
                both,
                "OnFailure=daily-job-resolve@%n.service\nOnSuccess=daily-job-alert@%n.service\n",
            ),
        ] {
            plant(job, from, to, &["U25"]);
        }
        // Also in [Service], where systemd does not read it: a handler
        // named outside the two hooks.
        let mut t = Tree::real();
        let text = t.files[&unit(job)].clone();
        t.set(
            &unit(job),
            &text.replace("[Service]\n", &format!("[Service]\n{both}")),
        );
        assert_rules(&crate::check(&t), &["U25"]);
        // Only in [Service].
        let mut t = Tree::real();
        t.replace(&unit(job), both, "");
        let text = t.files[&unit(job)].clone();
        t.set(
            &unit(job),
            &text.replace("[Service]\n", &format!("[Service]\n{both}")),
        );
        assert_rules(&crate::check(&t), &["U25"]);
    }
}

#[test]
fn no_other_unit_names_the_handlers() {
    // A unit outside the four jobs.
    plant(
        "md-collector@.service",
        "[Unit]\n",
        "[Unit]\nOnFailure=daily-job-alert@%n.service\n",
        &["U25"],
    );
    plant(
        "victoriametrics.service",
        "After=network.target\n",
        "After=network.target\nOnSuccess=daily-job-resolve@%n\n",
        &["U25"],
    );
    // A job that also starts a handler another way.
    plant(
        "md-archiver@.service",
        "After=md-lake-seal@%i.service\n",
        "After=md-lake-seal@%i.service\nWants=daily-job-alert@%n.service\n",
        &["U25"],
    );
    // A handler that starts the other one.
    plant(
        JOB_RESOLVE,
        "[Service]\n",
        "Wants=daily-job-alert@%i.service\n\n[Service]\n",
        &["U25"],
    );
}

#[test]
fn a_handler_starts_nothing_on_its_own_end() {
    for h in HANDLERS {
        for line in [
            "OnFailure=daily-job-alert@%n.service\n",
            "OnFailure=other.service\n",
            "OnSuccess=other.service\n",
        ] {
            plant(h, "[Service]\n", &format!("{line}\n[Service]\n"), &["U25"]);
        }
    }
}

#[test]
fn a_handler_posts_to_the_loopback_alertmanager_only() {
    // And pushes to the loopback VictoriaMetrics only (ADR-045).
    for (h, mode, other) in [
        (JOB_ALERT, "fire", "resolve"),
        (JOB_RESOLVE, "resolve", "fire"),
    ] {
        let line = format!("--alertmanager 127.0.0.1:9093 --vm 127.0.0.1:8428 {mode} %i");
        for to in [
            format!("--alertmanager 10.0.0.1:9093 --vm 127.0.0.1:8428 {mode} %i"),
            format!("--alertmanager 0.0.0.0:9093 --vm 127.0.0.1:8428 {mode} %i"),
            format!("--alertmanager 127.0.0.1:9094 --vm 127.0.0.1:8428 {mode} %i"),
            format!(
                "--alertmanager 127.0.0.1:9093 --alertmanager 192.0.2.1:9093 --vm 127.0.0.1:8428 {mode} %i"
            ),
            format!("--vm 127.0.0.1:8428 {mode} %i"),
            // VictoriaMetrics: another host, another port, missing (the
            // handler refuses a line without it), twice.
            format!("--alertmanager 127.0.0.1:9093 --vm 10.0.0.1:8428 {mode} %i"),
            format!("--alertmanager 127.0.0.1:9093 --vm 127.0.0.1:8429 {mode} %i"),
            format!("--alertmanager 127.0.0.1:9093 {mode} %i"),
            format!("--alertmanager 127.0.0.1:9093 --vm 127.0.0.1:8428 --vm 192.0.2.1:8428 {mode} %i"),
            // The other mode, or the unescaped instance (`-` becomes `/`).
            format!("--alertmanager 127.0.0.1:9093 --vm 127.0.0.1:8428 {other} %i"),
            format!("--alertmanager 127.0.0.1:9093 --vm 127.0.0.1:8428 {mode} %I"),
        ] {
            plant(h, &line, &to, &["U25"]);
        }
        // A second command.
        plant(
            h,
            "PrivateTmp=yes\n",
            &format!(
                "PrivateTmp=yes\nExecStartPost=/usr/local/bin/daily-job-alert --alertmanager 192.0.2.1:9093 {mode} %i\n"
            ),
            &["U25"],
        );
    }
}

#[test]
fn the_handlers_are_bounded_sandboxed_oneshots_of_hlobs() {
    for h in HANDLERS {
        plant(h, "MemoryMax=32M\n", "MemoryMax=64M\n", &["U6"]);
        plant(h, "User=hlobs\n", "", &["U15"]);
        plant(h, "User=hlobs\n", "User=root\n", &["U15"]);
        for (from, to) in [
            ("NoNewPrivileges=yes\n", ""),
            ("ProtectSystem=strict\n", "ProtectSystem=full\n"),
            ("ProtectHome=yes\n", ""),
            ("PrivateTmp=yes\n", ""),
            // It writes nowhere.
            (
                "PrivateTmp=yes\n",
                "PrivateTmp=yes\nReadWritePaths=/mnt/nvme/observability\n",
            ),
            ("[Service]\n", "PartOf=alertmanager.service\n\n[Service]\n"),
        ] {
            plant(h, from, to, &["U18"]);
        }
        for (from, to) in [
            ("Type=oneshot\n", "Type=simple\n"),
            ("TimeoutStartSec=90\n", ""),
            ("TimeoutStartSec=90\n", "TimeoutStartSec=infinity\n"),
            ("TimeoutStartSec=90\n", "TimeoutStartSec=90\nTimeoutSec=0\n"),
            ("IPAddressDeny=any\n", ""),
            ("IPAddressAllow=localhost\n", "IPAddressAllow=any\n"),
            (
                "IPAddressAllow=localhost\n",
                "IPAddressAllow=localhost\nIPAddressAllow=10.0.0.0/8\n",
            ),
        ] {
            plant(h, from, to, &["U25"]);
        }
        let mut t = Tree::real();
        t.remove(&unit(h));
        let f = crate::check(&t);
        for rule in ["U6", "U18", "U25"] {
            assert!(
                f.iter()
                    .any(|x| x.rule == rule && x.file == unit(h) && x.text == "missing"),
                "{rule}: {f:?}"
            );
        }
    }
    // A oneshot without a timer is a handler only by name.
    plant(
        "victorialogs.service",
        "Type=simple\n",
        "Type=oneshot\n",
        &["U2"],
    );
}

#[test]
fn the_handler_binary_and_units_are_in_the_install_map() {
    let entry = "[[binary]]\npackage = \"daily-job-alert\"\ndst = \"/usr/local/bin/daily-job-alert\"\nmode = \"0755\"\n";
    for to in [
        String::new(),
        entry.replace("\"0755\"", "\"0644\""),
        entry.replace(
            "/usr/local/bin/daily-job-alert",
            "/usr/local/lib/hl-oms-obs/daily-job-alert",
        ),
    ] {
        let mut t = Tree::real();
        t.replace(INSTALL, entry, &to);
        assert_rules(&crate::check(&t), &["U14"]);
    }
    for h in HANDLERS {
        let file = format!(
            "\n[[file]]\nsrc = \"systemd/{h}\"\ndst = \"/etc/systemd/system/{h}\"\nmode = \"0644\"\n"
        );
        let mut t = Tree::real();
        t.replace(INSTALL, &file, "");
        assert_rules(&crate::check(&t), &["U14"]);
    }
    // The unit runs a program that nothing installs: U14, and the pinned
    // command line.
    plant(
        JOB_ALERT,
        "ExecStart=/usr/local/bin/daily-job-alert ",
        "ExecStart=/usr/local/bin/daily-job-alert-old ",
        &["U14", "U25"],
    );
}

#[test]
fn the_seal_and_the_audit_record_their_tasks_on_the_loopback_vm_only() {
    for to in ["", " --vm 10.0.0.1:8428", " --vm 127.0.0.1:8429"] {
        plant(SEAL, " --vm 127.0.0.1:8428", to, &["U26"]);
    }
    let script = format!("{OBS}bin/{AUDIT_SCRIPT}");
    for (from, to) in [
        ("--vm 127.0.0.1:8428", "--vm 10.0.0.1:8428"),
        ("task verify_raw fail", "task verify_raw ok"),
        ("task audit_tables ok 0 \"$audit_start\"\n", ""),
    ] {
        let mut t = Tree::real();
        t.replace(&script, from, to);
        assert_rules(&crate::check(&t), &["U12"]);
    }
}

#[test]
fn the_archiver_pushes_its_metrics_to_the_loopback_vm_only() {
    let a = "md-archiver@.service";
    let line = " --vm 127.0.0.1:8428 $RETAIN_ARGS";
    for to in [
        // Missing (the run pushes nothing), another host or port, twice,
        // empty.
        " $RETAIN_ARGS",
        " --vm 10.0.0.1:8428 $RETAIN_ARGS",
        " --vm 127.0.0.1:8429 $RETAIN_ARGS",
        " --vm 127.0.0.1:8428 --vm 192.0.2.1:8428 $RETAIN_ARGS",
        " --vm= $RETAIN_ARGS",
    ] {
        plant(a, line, to, &["U26"]);
    }
    // Its only network is the loopback.
    for (from, to) in [
        ("IPAddressDeny=any\n", ""),
        ("IPAddressDeny=any\n", "IPAddressDeny=10.0.0.0/8\n"),
        ("IPAddressAllow=localhost\n", ""),
        ("IPAddressAllow=localhost\n", "IPAddressAllow=any\n"),
    ] {
        plant(a, from, to, &["U26"]);
    }
}
