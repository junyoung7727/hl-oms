//! The metric catalogue (ADR-035 D7): `deploy/observability/metrics.toml`
//! and the `record` names of the rule files. Rules R2 (a row names a file
//! that has the name as a literal, or quant-data-platform, whose files are
//! not here) and R2b (one name has one writer).

use std::collections::{BTreeMap, BTreeSet};

use crate::expr;
use crate::rules;
use crate::tree::{Finding, Parsed, Tree, finding};

const CATALOGUE: &str = "deploy/observability/metrics.toml";
/// The `source` of a metric that the programs or rules of the
/// quant-data-platform repository write: only its name and labels are known.
const QDP: &str = "quant-data-platform";

/// Who writes a name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Writer {
    /// A `[[metric]]` row: hl-oms pushes it.
    Hl,
    /// A `[[stack]]` row: a tool of the stack exports it.
    Stack,
    /// A `[[metric]]` row whose source is quant-data-platform.
    Qdp,
    /// A recording rule of a rule file.
    Record,
}

#[derive(Default)]
pub struct Catalogue {
    /// Name → (writer, labels).
    pub metrics: BTreeMap<String, (Writer, BTreeSet<String>)>,
}

impl Catalogue {
    pub fn has(&self, name: &str) -> bool {
        self.metrics.contains_key(name)
    }

    /// A label is known when some entry has it; `job` and `instance` are
    /// added by the scrape (and by vmalert's queries) to every stack series.
    pub fn knows_label(&self, label: &str) -> bool {
        label == "job"
            || label == "instance"
            || self.metrics.values().any(|(_, l)| l.contains(label))
    }

    fn add(&mut self, name: &str, w: Writer, labels: BTreeSet<String>, out: &mut Vec<Finding>) {
        if let Some((prev, _)) = self.metrics.get(name) {
            let file = match w {
                Writer::Record => "deploy/observability/vmalert/metrics/",
                _ => CATALOGUE,
            };
            finding(
                out,
                file,
                "R2b",
                format!("{name} has two writers ({prev:?} and {w:?}): one name, one writer"),
            );
            return;
        }
        self.metrics.insert(name.to_string(), (w, labels));
    }
}

fn strings(v: Option<&toml::Value>) -> Option<Vec<String>> {
    v?.as_array()?
        .iter()
        .map(|x| x.as_str().map(str::to_string))
        .collect()
}

/// The label vmalert adds to a log record's series: the name of the stats
/// result (`count() as errors` → `stats_result="errors"`).
const STATS_RESULT: &str = "stats_result";

/// The fields of the first `| stats by (…)` of a LogsQL expression.
fn stats_by(e: &str) -> Vec<String> {
    let Some((_, rest)) = e.split_once("| stats") else {
        return Vec::new();
    };
    rest.trim_start()
        .strip_prefix("by")
        .map(str::trim_start)
        .and_then(|r| r.strip_prefix('('))
        .and_then(|r| r.split_once(')'))
        .map(|(list, _)| {
            list.split(',')
                .map(str::trim)
                .filter(|f| !f.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

pub fn build(t: &Tree, p: &Parsed, out: &mut Vec<Finding>) -> Catalogue {
    let mut c = Catalogue::default();
    let Some(doc) = p.toml.get(CATALOGUE) else {
        finding(out, CATALOGUE, "R2", "missing");
        return c;
    };
    let row = |v: &toml::Value, keys: &[&str]| -> Option<Vec<String>> {
        keys.iter()
            .map(|k| v.get(*k).and_then(|x| x.as_str()).map(str::to_string))
            .collect()
    };
    for (i, m) in doc
        .get("metric")
        .and_then(|v| v.as_array())
        .into_iter()
        .flatten()
        .enumerate()
    {
        let (Some(f), Some(labels)) = (row(m, &["name", "source"]), strings(m.get("labels")))
        else {
            finding(
                out,
                CATALOGUE,
                "R2",
                format!("[[metric]] {} needs name, labels and source", i + 1),
            );
            continue;
        };
        let (name, source) = (&f[0], &f[1]);
        if source == QDP {
            c.add(name, Writer::Qdp, labels.into_iter().collect(), out);
            continue;
        }
        let literal = format!("\"{name}\"");
        match t.files.get(source.as_str()) {
            None => finding(
                out,
                CATALOGUE,
                "R2",
                format!("{name}: source {source} is not a file the check reads (tree::ANCHORS)"),
            ),
            Some(text) if !text.contains(&literal) => finding(
                out,
                CATALOGUE,
                "R2",
                format!("{name}: {source} has no literal {literal}"),
            ),
            Some(_) => {}
        }
        c.add(name, Writer::Hl, labels.into_iter().collect(), out);
    }
    for (i, m) in doc
        .get("stack")
        .and_then(|v| v.as_array())
        .into_iter()
        .flatten()
        .enumerate()
    {
        let f = row(m, &["name", "component", "version"]);
        let labels = strings(m.get("labels"));
        match (f, labels) {
            (Some(f), Some(labels)) if f.iter().all(|x| !x.trim().is_empty()) => {
                c.add(&f[0], Writer::Stack, labels.into_iter().collect(), out);
            }
            _ => finding(
                out,
                CATALOGUE,
                "R2",
                format!(
                    "[[stack]] {} needs name, labels and a non-empty component and version",
                    i + 1
                ),
            ),
        }
    }
    // A record has the labels of the metrics its expression reads and the
    // labels the rule sets. A log record (vmalert-logs remote-writes it) has
    // the fields of its `stats by (…)` and `stats_result`, the stats
    // result's name (vmalert v1.157.0, ADR-045).
    for r in &rules::collect(p).0 {
        let Some(name) = r.record() else { continue };
        let mut labels: BTreeSet<String> = BTreeSet::new();
        let e = r.expr().unwrap_or("");
        if r.vlogs {
            labels.extend(stats_by(e));
            labels.insert(STATS_RESULT.to_string());
        } else {
            for n in expr::scan(e).names {
                if let Some((_, l)) = c.metrics.get(&n) {
                    labels.extend(l.iter().cloned());
                }
            }
        }
        labels.extend(r.label_keys());
        c.add(name, Writer::Record, labels, out);
    }
    c
}

// Tests.

use crate::rules::{LOGS, with_log_rules};
use crate::{assert_rules, check};

const OMS: &str = "deploy/observability/vmalert/metrics/oms.rules.json";
const SYSTEM: &str = "deploy/observability/vmalert/metrics/system.rules.json";

#[test]
fn a_name_in_no_part_of_the_catalogue_fails() {
    // In none of the parts: not pushed by hl-oms, not a quant-data-platform
    // row, not a record.
    let mut t = Tree::real();
    t.replace(
        SYSTEM,
        "increase(alertmanager_notifications_failed_total{integration=\\\"telegram\\\"}[10m]) > 0",
        "increase(lake_audit_runs_total[10m]) > 0",
    );
    let f = check(&t);
    assert_rules(&f, &["R1"]);
    assert!(f[0].text.contains("lake_audit_runs_total"), "{f:?}");
    // Each part on its own makes a name known.
    let t = Tree::real();
    let mut out = Vec::new();
    let p = crate::tree::parse(&t, &mut out);
    let c = build(&t, &p, &mut out);
    assert!(out.is_empty(), "{out:?}");
    for (name, w) in [
        ("obs_push_queue_lines", Writer::Hl),
        ("up", Writer::Stack),
        ("lake_audit_fail_total", Writer::Qdp),
        ("journal_disk_days_left", Writer::Record),
    ] {
        assert_eq!(c.metrics.get(name).map(|x| x.0), Some(w), "{name}");
    }
    assert!(!c.has("lake_audit_runs_total"));
}

#[test]
fn a_removed_recording_rule_makes_its_name_unknown() {
    let mut t = Tree::real();
    t.replace(
        OMS,
        "\"record\": \"journal_disk_days_left\"",
        "\"record\": \"journal_disk_days_left_v2\"",
    );
    // The two days-left alerts read a name nobody writes; the design's
    // record is gone.
    let f = check(&t);
    assert_rules(&f, &["R1", "R7"]);
    assert_eq!(f.iter().filter(|x| x.rule == "R1").count(), 2, "{f:?}");
}

/// The catalogue of a tree, and its findings.
fn catalogue_of(t: &Tree) -> (Catalogue, Vec<Finding>) {
    let mut out = Vec::new();
    let p = crate::tree::parse(t, &mut out);
    let c = build(t, &p, &mut out);
    (c, out)
}

#[test]
fn a_log_recording_rule_names_a_metric_with_its_by_fields() {
    // vmalert records a vlogs rule per group of its `stats by (…)` and adds
    // the stats result's name as `stats_result` (ADR-045).
    let (c, out) = catalogue_of(&with_log_rules());
    assert!(out.is_empty(), "{out:?}");
    let labels = |c: &Catalogue| c.metrics.get("planted_error_lines_5m").cloned();
    let want = |l: &[&str]| -> BTreeSet<String> { l.iter().map(|x| x.to_string()).collect() };
    assert_eq!(
        labels(&c),
        Some((Writer::Record, want(&["stats_result", "venue"])))
    );
    // Other `by` lists, the rule's own labels, no list.
    for (from, to, l) in [
        (
            "stats by (venue) count() as errors\"",
            "stats by(venue, level) count() as errors\"",
            &["level", "stats_result", "venue"][..],
        ),
        (
            "stats by (venue) count() as errors\"",
            "stats count() as errors\"",
            &["stats_result"][..],
        ),
        (
            "\"record\": \"planted_error_lines_5m\",",
            "\"record\": \"planted_error_lines_5m\", \"labels\": {\"host\": \"pc\"},",
            &["host", "stats_result", "venue"][..],
        ),
    ] {
        let mut t = with_log_rules();
        t.replace(LOGS, from, to);
        let (c, _) = catalogue_of(&t);
        assert_eq!(labels(&c), Some((Writer::Record, want(l))), "{to}");
    }
}

#[test]
fn a_catalogue_row_without_its_source_literal_fails() {
    // The source no longer has the name.
    let mut t = Tree::real();
    t.replace(
        "crates/oms-projector/src/projector.rs",
        "\"journal_disk_free_bytes\"",
        "\"journal_disk_free\"",
    );
    assert_rules(&check(&t), &["R2"]);
    // The row names a file that does not have it.
    let mut t = Tree::real();
    t.replace(
        CATALOGUE,
        "labels = [\"venue\", \"account\"]\nsource = \"crates/oms-projector/src/projector.rs\"",
        "labels = [\"venue\", \"account\"]\nsource = \"crates/oms-projector/src/metrics.rs\"",
    );
    assert_rules(&check(&t), &["R2"]);
    // Only the exact name of the other repository stands for its files.
    let mut t = Tree::real();
    t.replace(
        CATALOGUE,
        "labels = [\"venue\", \"account\"]\nsource = \"crates/oms-projector/src/projector.rs\"",
        "labels = [\"venue\", \"account\"]\nsource = \"quant-data-platforms\"",
    );
    assert_rules(&check(&t), &["R2"]);
    // A file the check does not read.
    let mut t = Tree::real();
    t.replace(
        CATALOGUE,
        "source = \"crates/obs-push/src/lib.rs\"\n\n[[metric]]\nname = \"obs_push_queue_lines\"",
        "source = \"crates/obs-push/src/main.rs\"\n\n[[metric]]\nname = \"obs_push_queue_lines\"",
    );
    assert_rules(&check(&t), &["R2"]);
    // A row without a source, a stack row without a version.
    let mut t = Tree::real();
    t.replace(
        CATALOGUE,
        "name = \"obs_push_queue_lines\"\nlabels = [\"service\", \"venue\", \"account\", \"endpoint\"]\nsource = \"crates/obs-push/src/lib.rs\"\n",
        "name = \"obs_push_queue_lines\"\nlabels = [\"service\", \"venue\", \"account\", \"endpoint\"]\n",
    );
    assert_rules(&check(&t), &["R2"]);
    let mut t = Tree::real();
    t.replace(
        CATALOGUE,
        "name = \"vmalert_execution_errors_total\"\nlabels = [\"job\", \"instance\"]\ncomponent = \"vmalert\"\nversion = \"v1.157.0\"",
        "name = \"vmalert_execution_errors_total\"\nlabels = [\"job\", \"instance\"]\ncomponent = \"vmalert\"\nversion = \" \"",
    );
    assert_rules(&check(&t), &["R2"]);
}

#[test]
fn a_name_with_two_writers_fails() {
    // A quant-data-platform metric that hl-oms also pushes.
    let mut t = Tree::real();
    let text = format!(
        "{}\n[[metric]]\nname = \"oms_up\"\nlabels = [\"venue\", \"account\"]\nsource = \"quant-data-platform\"\n",
        t.files[CATALOGUE]
    );
    t.set(CATALOGUE, &text);
    let f = check(&t);
    assert_rules(&f, &["R2b"]);
    assert!(f[0].text.contains("oms_up has two writers"), "{f:?}");
    // A record named like a pushed metric, and like a quant-data-platform one.
    for name in ["journal_disk_free_bytes", "lake_disk_days_left"] {
        let mut t = Tree::real();
        t.replace(
            OMS,
            "\"record\": \"journal_disk_days_left\"",
            &format!("\"record\": \"{name}\""),
        );
        let f = check(&t);
        let want = format!("{name} has two writers");
        assert!(f.iter().any(|x| x.rule == "R2b" && x.text.contains(&want)), "{f:?}");
    }
    // One record written by two rules.
    let mut t = Tree::real();
    let mut v: serde_json::Value = serde_json::from_str(&t.files[OMS]).unwrap();
    let rules = v["groups"][0]["rules"].as_array_mut().unwrap();
    assert_eq!(rules[0]["record"], "journal_disk_days_left");
    let mut copy = rules[0].clone();
    copy["record"] = "journal_disk_days_left_v2".into();
    rules.push(copy.clone());
    rules.push(copy);
    t.set(OMS, &v.to_string());
    assert_rules(&check(&t), &["R2b"]);
}

/// The series the projector pushes and the labels it gives them
/// (`crates/oms-projector/src/metrics.rs`; `journal_disk_free_bytes` in
/// `projector.rs`).
const PROJECTOR: &[(&str, &[&str])] = &[
    ("oms_up", &["venue", "account"]),
    ("oms_heartbeat_ts", &["venue", "account"]),
    ("oms_journal_durable_seq", &["venue", "account"]),
    ("projector_lag_records", &["venue", "account"]),
    ("projector_cursor_seq", &["venue", "account"]),
    ("projector_pending_lines", &["venue", "account"]),
    ("projector_unconfirmed_records", &["venue", "account"]),
    ("projector_tail_error", &["venue", "account"]),
    ("projector_caught_up", &["venue", "account"]),
    ("projector_rejected_lines", &["venue", "account"]),
    ("oms_halt", &["venue", "account"]),
    ("oms_holds", &["venue", "account", "reason"]),
    ("oms_open_orders", &["venue", "account"]),
    ("oms_in_doubt_orders", &["venue", "account"]),
    ("oms_parked_fills", &["venue", "account"]),
    ("oms_position_qty", &["venue", "account", "symbol"]),
    ("oms_realized_pnl", &["venue", "account", "symbol"]),
    ("oms_upnl", &["venue", "account", "symbol"]),
    ("oms_account_value", &["venue", "account"]),
    ("oms_margin_ratio", &["venue", "account", "symbol"]),
    ("oms_limit", &["venue", "account", "kind", "symbol"]),
    ("oms_limit_distance", &["venue", "account", "kind", "symbol"]),
    ("journal_disk_free_bytes", &["venue", "account"]),
    ("oms_strategy_pnl_usdt", &["venue", "account", "strategy", "kind"]),
    ("oms_strategy_position_usdt", &["venue", "account", "strategy", "symbol"]),
    ("oms_open_order_count", &["venue", "account", "strategy", "symbol", "side", "state"]),
    ("oms_open_order_notional_usdt", &["venue", "account", "strategy", "symbol", "side", "state"]),
    ("oms_open_order_age_s", &["venue", "account", "strategy", "symbol", "side", "state"]),
    ("oms_account_mm_ratio", &["venue", "account"]),
];

/// The series the watcher exports and the labels it gives them, besides
/// `venue`, `host` and `watcher` on every series
/// (`crates/watcher/src/metrics.rs`), with the file that holds the name.
const WATCHER: &[(&str, &[&str], &str)] = &[
    ("watcher_up", &[], "metrics.rs"),
    ("watcher_differences", &["check"], "engine.rs"),
    ("watcher_mismatch_active", &["check"], "engine.rs"),
    ("watcher_check_age_s", &["check"], "engine.rs"),
    ("watcher_request_errors_total", &["endpoint", "class"], "rest.rs"),
    ("watcher_journal_error", &[], "engine.rs"),
    ("watcher_journal_seq", &[], "engine.rs"),
    ("watcher_mismatches_total", &["check"], "engine.rs"),
    ("watcher_heartbeat_ok_ts", &[], "oms.rs"),
    ("watcher_auth_rejected", &[], "rest.rs"),
    ("watcher_requests_total", &["endpoint"], "rest.rs"),
    ("watcher_alerts_queued", &[], "alert.rs"),
    ("watcher_alerts_delivered_total", &[], "alert.rs"),
    ("watcher_alerts_dropped_total", &[], "alert.rs"),
    ("watcher_alert_failures_total", &[], "alert.rs"),
    ("watcher_api_key_days_left", &[], "start.rs"),
    ("watcher_public_ip_ok", &[], "start.rs"),
    ("watcher_w5_armed", &[], "runtime.rs"),
    ("watcher_kill_active", &[], "runtime.rs"),
    ("watcher_kills_total", &[], "runtime.rs"),
    ("watcher_kill_cancel_all_total", &[], "runtime.rs"),
    ("watcher_kill_halt_owed", &[], "runtime.rs"),
    ("watcher_kill_step", &["step"], "runtime.rs"),
    ("watcher_kill_round", &[], "runtime.rs"),
    ("watcher_kill_remaining", &[], "runtime.rs"),
    ("watcher_oms_silence_s", &[], "runtime.rs"),
    ("watcher_position_qty", &["symbol"], "engine.rs"),
];

#[test]
fn every_projector_and_watcher_series_is_catalogued() {
    let t = Tree::real();
    let mut out = Vec::new();
    let p = crate::tree::parse(&t, &mut out);
    let c = build(&t, &p, &mut out);
    assert!(out.is_empty(), "{out:?}");
    for (name, labels) in PROJECTOR {
        let want: BTreeSet<String> = labels.iter().map(|l| l.to_string()).collect();
        assert_eq!(c.metrics.get(*name), Some(&(Writer::Hl, want)), "{name}");
    }
    let doc = &p.toml[CATALOGUE];
    for (name, labels, file) in WATCHER {
        let mut want: BTreeSet<String> = labels.iter().map(|l| l.to_string()).collect();
        want.extend(["venue", "account", "host", "watcher"].map(String::from));
        assert_eq!(c.metrics.get(*name), Some(&(Writer::Hl, want)), "{name}");
        let row = doc["metric"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["name"].as_str() == Some(name))
            .unwrap();
        let source = format!("crates/watcher/src/{file}");
        assert_eq!(row["source"].as_str(), Some(source.as_str()), "{name}");
    }
    let hl = c
        .metrics
        .iter()
        .filter(|(n, (w, _))| *w == Writer::Hl && n.starts_with("watcher_"))
        .count();
    assert_eq!(hl, WATCHER.len());
    // A row removed: the rule that reads it names an unknown metric.
    let mut t = Tree::real();
    t.replace(
        CATALOGUE,
        "[[metric]]\nname = \"oms_parked_fills\"\nlabels = [\"venue\", \"account\"]\nsource = \"crates/oms-projector/src/metrics.rs\"\n",
        "",
    );
    let f = check(&t);
    assert_rules(&f, &["R1"]);
    assert!(f[0].text.starts_with("OmsParkedFills: oms_parked_fills"), "{f:?}");
    // A watcher row removed: the rule that reads it names an unknown metric.
    let mut t = Tree::real();
    t.replace(
        CATALOGUE,
        "[[metric]]\nname = \"watcher_kill_halt_owed\"\nlabels = [\"venue\", \"account\", \"host\", \"watcher\"]\nsource = \"crates/watcher/src/runtime.rs\"\n",
        "",
    );
    let f = check(&t);
    assert_rules(&f, &["R1"]);
    assert!(f[0].text.starts_with("WatcherKillHaltOwed: watcher_kill_halt_owed"), "{f:?}");
    // The projector's file no longer has the name.
    let mut t = Tree::real();
    t.replace(
        "crates/oms-projector/src/metrics.rs",
        "o.push(\"oms_halt\",",
        "o.push(\"oms_halted\",",
    );
    assert_rules(&check(&t), &["R2"]);
    // Nor the watcher's.
    let mut t = Tree::real();
    t.replace(
        "crates/watcher/src/start.rs",
        "pub const DAYS_LEFT: &str = \"watcher_api_key_days_left\";",
        "pub const DAYS_LEFT: &str = \"watcher_key_days_left\";",
    );
    assert_rules(&check(&t), &["R2"]);
}
