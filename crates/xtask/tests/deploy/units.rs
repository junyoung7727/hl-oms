//! Unit rules: memory caps, timers, the protected units, the trading slice,
//! listeners, storage paths, store and vmalert flags, the install map,
//! service identity, the text of command lines, the stack units' restart and
//! sandbox settings (ADR-035); the OMS units: the OMS started by a person
//! only, the watcher's restart, their identities and the stop permission,
//! the journal mount and state directories, their sandbox (ADR-036); the
//! handlers of a daily job's end (ADR-043).
//!
//! The market-data units (collector, seal, archiver, audit, export) are
//! files of quant-data-platform and checked there: rules U5, U7, U13, U16
//! and U26 went with them, and their numbers are not used again.

use std::collections::BTreeSet;

use crate::tree::{Finding, Parsed, Tree, Unit, file_name, finding};

const OBS: &str = "deploy/observability/";

/// Units that the kernel must keep alive under memory pressure (U3,
/// protected group).
pub const PROTECTED: &[&str] = &["oms-node.service", "watcher.service"];
/// U4: the `MemoryMin` of `md-collector@.service`, a unit of
/// quant-data-platform that runs in the same `trading.slice`: the slice
/// here must also reserve it.
const COLLECTOR_MEMORY_MIN: u64 = 512 << 20;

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
const STORE_FLAGS: &[&str] = &["storageDataPath", "storage.path"];
const STORES: &[(&str, &str)] = &[
    ("victoriametrics.service", "storageDataPath"),
    ("victorialogs.service", "storageDataPath"),
    ("alertmanager.service", "storage.path"),
];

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
    ("oms-node.service", "512M"),
    ("watcher.service", "100M"),
    ("oms-projector.service", "100M"),
];

/// U12: the KR pipeline's checkouts (with `-official` and any other suffix):
/// no file under `deploy/` names them.
const KR_CHECKOUT: &str = "/mnt/nvme/gitproject/quant-data-platform";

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
const PROJECTOR: &str = "oms-projector.service";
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
const JOURNAL_READERS: &[&str] = &[WATCHER, PROJECTOR];
/// U23: `/run` is read-only under `ProtectSystem=strict`, and flock creates
/// its lock file there.
const RUN_LOCK: &str = "/run/lock";
/// U23: the kill marker's directory, `/var/lib/hl-oms` (persistent, shared by
/// the OMS and the watcher).
const MARKER_DIR: &str = "hl-oms";

/// U24: the sandbox of the OMS units.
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
/// U25 (ADR-043, ADR-045): the handlers of a daily job's end. The jobs are
/// units of quant-data-platform (and its KR pipeline): each one's
/// `OnFailure=` starts the alert handler and its `OnSuccess=` the resolve
/// handler, with the job unit's full name as instance; the handlers post to
/// the loopback Alertmanager, push the job metrics to the loopback
/// VictoriaMetrics, and start nothing when they fail themselves.
const JOB_ALERT: &str = "daily-job-alert@.service";
const JOB_RESOLVE: &str = "daily-job-resolve@.service";
const HANDLERS: &[&str] = &[JOB_ALERT, JOB_RESOLVE];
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

/// U14: where a binary of this workspace (`[[binary]]` of the install map)
/// goes, and its mode.
const BIN_DIR: &str = "/usr/local/bin/";
const BIN_MODE: &str = "0755";

/// U14: install paths a unit here names whose file quant-data-platform
/// installs.
const INSTALLED_BY_QDP: &[&str] = &["/etc/hl-oms-obs/vmalert/logs/market-data-logs.rules.json"];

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
    u3_protected(p, out);
    u4_slice(p, out);
    u6_design_caps(p, out);
    u8_listeners(p, out);
    u9_stores(p, out);
    u10_u11_flags(p, out);
    u12_kr_checkout(t, out);
    u14_install_map(t, p, out);
    u15_identity(p, out);
    u17_exec_text(p, out);
    u18_stack_settings(p, out);
    u19_no_environment_file(p, out);
    u20_oms_started_by_a_person(t, p, out);
    u21_watcher_restart(p, out);
    u22_identities(t, p, out);
    u23_journal_and_state(p, out);
    u24_sandbox(p, out);
    u25_job_handlers(p, out);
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

fn u3_protected(p: &Parsed, out: &mut Vec<Finding>) {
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
        .sum::<u64>()
        + COLLECTOR_MEMORY_MIN;
    for u in required(p, "trading.slice", "U4", out) {
        expect(u, "U4", ("Slice", "CPUWeight", Is("1000")), out);
        let have = u.ini.one("Slice", "MemoryMin").and_then(size);
        if have.is_none_or(|h| h < need) {
            finding(
                out,
                &u.path,
                "U4",
                format!(
                    "[Slice] MemoryMin must reserve at least the {need} bytes of MemoryMin of its units and of quant-data-platform's collector"
                ),
            );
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

fn u12_kr_checkout(t: &Tree, out: &mut Vec<Finding>) {
    for (path, text) in t.files.iter().filter(|(k, _)| k.starts_with("deploy/")) {
        if text.contains(KR_CHECKOUT) {
            finding(
                out,
                path,
                "U12",
                format!("names {KR_CHECKOUT}: no unit here runs from the KR pipeline's checkout"),
            );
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
            if !dsts.iter().chain(INSTALLED_BY_QDP).any(|d| glob(want, d)) {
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

fn u19_no_environment_file(p: &Parsed, out: &mut Vec<Finding>) {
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
}

fn u25_job_handlers(p: &Parsed, out: &mut Vec<Finding>) {
    // The handlers are named by the hooks of the jobs' units only, none of
    // which is here (and run their own binary): a handler started any other
    // way posts for a unit that did not end.
    for u in &p.units {
        let handler = HANDLERS.contains(&u.name.as_str());
        for (section, key, value) in &u.ini.entries {
            let own = handler && section == "Service" && key == "ExecStart";
            if !own && HANDLER_NAMES.iter().any(|n| value.contains(n)) {
                finding(
                    out,
                    &u.path,
                    "U25",
                    format!(
                        "[{section}] {key} names a daily-job handler: no unit of this repository starts one"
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
    plant("oms-node.service", "IOWeight=1000\n", "IOWeight=100\n", &["U3"]);
    plant("watcher.service", "MemoryMin=50M\n", "", &["U3"]);
    // More than the slice reserves.
    plant(
        "oms-node.service",
        "MemoryMin=256M\n",
        "MemoryMin=512M\n",
        &["U3", "U4"],
    );
    // Half of the cap, in bytes.
    plant("oms-node.service", "MemoryMax=512M\n", "MemoryMax=524288K\n", &[]);
    // The unit itself gone.
    for name in PROTECTED {
        let mut t = Tree::real();
        t.remove(&unit(name));
        let f = crate::check(&t);
        assert!(
            f.iter()
                .any(|x| x.rule == "U3" && x.file == unit(name) && x.text == "missing"),
            "{f:?}"
        );
    }
}

#[test]
fn an_oms_or_watcher_unit_without_memory_swap_max_zero_fails() {
    for name in ["oms-node.service", "watcher.service"] {
        plant(name, "MemorySwapMax=0\n", "", &["U3"]);
        plant(name, "MemorySwapMax=0\n", "MemorySwapMax=1G\n", &["U3"]);
    }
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
    plant("daily-job-alert@.service", "MemoryMax=32M\n", "", &["U1", "U6"]);
    plant(
        "daily-job-resolve@.service",
        "MemoryMax=32M\n",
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
        "victorialogs.service",
        "MemoryMax=1G\n",
        "MemoryMax=2G\n",
        &["U6"],
    );
    plant(
        "victorialogs.service",
        "MemoryMax=1G\n",
        "MemoryMax=1024M\n",
        &[],
    );
    // The OMS, the watcher and the projector (design §8.5).
    plant(
        "oms-projector.service",
        "MemoryMax=100M\n",
        "MemoryMax=200M\n",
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

/// A oneshot service and its timer, neither of them a unit of this
/// repository: what a daily job here would look like.
const JOB_SERVICE: &str = "[Unit]\nDescription=x\n\n[Service]\nType=oneshot\nMemoryMax=1G\nExecStart=/bin/true\n";
const JOB_TIMER: &str = "[Unit]\nDescription=x\n\n[Timer]\nOnCalendar=daily\nPersistent=true\n";

/// Adds `systemd/<name>` with its install entry.
fn add_unit(t: &mut Tree, name: &str, text: &str) {
    let dst = format!("/etc/systemd/system/{name}");
    add_installed(t, &format!("systemd/{name}"), text, &dst, "0644");
}

/// The real tree with the job `x@.service` and this timer.
fn with_job(timer: &str) -> Tree {
    let mut t = Tree::real();
    add_unit(&mut t, "x@.service", JOB_SERVICE);
    add_unit(&mut t, "x@.timer", timer);
    t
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
    add_unit(&mut t, "x@.service", JOB_SERVICE);
    assert_rules(&crate::check(&t), &["U2"]);
    assert_rules(&crate::check(&with_job(JOB_TIMER)), &[]);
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
    let t = with_job(&format!("{JOB_TIMER}Unit=y@%i.service\n"));
    assert_rules(&crate::check(&t), &["U2"]);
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
    // A path in a variable: the value the unit sets is checked.
    let vm = "victoriametrics.service";
    let flag = "-storageDataPath=/mnt/nvme/observability/victoria-metrics";
    let user = "User=hlobs\n";
    for (value, dir, rules) in [
        ("$DIR", "Environment=DIR=/mnt/nvme/observability/victoria-metrics\n", &[][..]),
        ("${DIR}", "Environment=DIR=/mnt/nvme/observability/victoria-metrics\n", &[][..]),
        ("${DIR}", "Environment=DIR=/home/x\n", &["U9"][..]),
        // The variable not set, another one set, cleared by an empty line.
        ("${DIR}", "", &["U9"][..]),
        ("$OTHER", "Environment=DIR=/mnt/nvme/x\n", &["U9"][..]),
        ("${DIR}", "Environment=DIR=/mnt/nvme/x\nEnvironment=\n", &["U9"][..]),
    ] {
        let mut t = with(vm, flag, &format!("-storageDataPath={value}"));
        t.replace(&unit(vm), user, &format!("{user}{dir}"));
        assert_rules(&crate::check(&t), rules);
    }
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
    ] {
        plant(name, from, to, &["U9"]);
    }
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
            "dst = \"/etc/systemd/system/grafana.service\"",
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
        "oms-projector.service",
        "RestartSec=10\n",
        "RestartSec=10\nEnvironment=HOOK=/usr/local/lib/hl-oms-obs/hook.sh\n",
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
    // The log rules are a file of quant-data-platform: that path only.
    let logs = "/etc/hl-oms-obs/vmalert/logs/*.json";
    for to in [
        "/etc/hl-oms-obs/vmalert/log/*.json",
        "/etc/hl-oms-obs/vmalert/logs/*.yaml",
        "/etc/hl-oms-obs/vmalert/logs/other.rules.json",
    ] {
        plant("vmalert-logs.service", logs, to, &["U14"]);
    }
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
fn a_unit_with_an_environment_file_fails() {
    // Values from a file the check cannot read.
    for (name, line) in [
        ("oms-projector.service", "RestartSec=10\n"),
        ("watcher.service", "TimeoutStopSec=30\n"),
        ("oms-node.service", "TimeoutStopSec=60\n"),
    ] {
        for file in ["/etc/default/x", "-/etc/default/x"] {
            plant(name, line, &format!("{line}EnvironmentFile={file}\n"), &["U19"]);
        }
    }
}

#[test]
fn stack_units_run_as_hlobs_and_never_as_root() {
    // Any unit, also one of no other rule: root is not written out.
    let mut t = Tree::real();
    let root = JOB_SERVICE.replace("Type=oneshot\n", "Type=simple\nUser=root\n");
    add_unit(&mut t, "extra@.service", &root);
    assert_rules(&crate::check(&t), &["U15"]);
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
fn no_deploy_file_names_the_kr_checkouts() {
    // The KR pipeline's checkouts, in a unit or any other deploy file. A
    // comment counts too: the path is not written anywhere under deploy/.
    let kr = "/mnt/nvme/gitproject/quant-data-platform";
    for text in [
        format!("Environment=QDP_CHECKOUT={kr}\n"),
        format!("Environment=QDP_CHECKOUT={kr}-official\n"),
        format!("# not {kr}\n"),
    ] {
        plant(
            "oms-projector.service",
            "RestartSec=10\n",
            &format!("RestartSec=10\n{text}"),
            &["U12"],
        );
    }
    let mut t = Tree::real();
    let map = format!("# {kr}/x\n{}", t.files[INSTALL]);
    t.set(INSTALL, &map);
    assert_rules(&crate::check(&t), &["U12"]);
}

#[test]
fn an_exec_line_with_shell_substitution_fails() {
    let extra = |line: &str| {
        let mut t = Tree::real();
        let text = JOB_SERVICE.replace("Type=oneshot\n", "Type=simple\n");
        add_unit(&mut t, "extra@.service", &text.replace("ExecStart=/bin/true\n", line));
        crate::check(&t)
    };
    // systemd runs no shell: $( and backticks reach the program as text.
    for to in [
        "ExecStart=/bin/echo $(date +%%F)\n",
        "ExecStart=/bin/echo `date`\n",
        // A specifier other than %i, %I, %n and %% is expanded or refused.
        "ExecStart=/bin/echo %h\n",
        "ExecStart=/bin/echo %i %\n",
        "ExecStart=/bin/echo 100%\n",
        "ExecStart=/bin/true\nExecStopPost=/bin/echo $(id -u)\n",
    ] {
        assert_rules(&extra(to), &["U17"]);
    }
    plant(
        "victoriametrics.service",
        "-retentionPeriod=1y",
        "-retentionPeriod=1y -x=%t",
        &["U17"],
    );
    // %%, %i, %I and %n pass.
    assert_rules(&extra("ExecStart=/bin/echo %i %I %n 100%%\n"), &[]);
    // Outside Exec* lines the rule does not apply.
    assert_rules(&extra("ExecStart=/bin/true\nSyslogIdentifier=x-%H\n"), &[]);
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
    let t = with_job(&format!("{JOB_TIMER}Unit=oms-node.service\n"));
    assert_rules(&crate::check(&t), &["U2", "U20"]);
    // Ordering is allowed, before as after.
    plant(
        projector,
        after,
        &format!("{after}Before=oms-node.service\n"),
        &[],
    );
    // A timer of its own name starts it without naming it: U2 accepts it,
    // U20 does not.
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
        "oms-projector.service",
        "RequiresMountsFor=/mnt/nvme/hl-oms-journal\n",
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
    for name in ["watcher.service", "oms-projector.service"] {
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
fn a_lock_under_run_lock_needs_its_directory() {
    // Any unit that takes a lock under /run/lock with a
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
        format!("{entry}\n{}", entry.replace("tg-relay", "unused-tool")),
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
fn no_other_unit_names_the_handlers() {
    plant(
        "oms-projector.service",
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
    // Started another way, or in a section systemd does not read it in.
    plant(
        "victoriametrics.service",
        "After=network.target\n",
        "After=network.target\nWants=daily-job-alert@%n.service\n",
        &["U25"],
    );
    plant(
        "oms-projector.service",
        "RestartSec=10\n",
        "RestartSec=10\nOnFailure=daily-job-alert@%n.service\n",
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
