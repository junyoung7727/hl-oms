//! Grafana rules (ADR-035 D9): G1 the listener, G2 alerting, anonymous
//! access and Grafana's /metrics off, G3 the admin password from a file, G4 the two datasources,
//! G5 the dashboard provider and the provisioning path, G6 the panels'
//! datasources and targets, G7 the dashboards' expressions against the
//! metric catalogue, G8 the seven dashboards and the panels pinned to an
//! alert or a design question, G9 Grafana's data on the lake disk, G10 the
//! event timeline's kinds against the journal's event names, G11 the scale
//! rule of the market-data dashboards (ADR-044) and of D6's content rows
//! (ADR-046).

use std::collections::BTreeSet;

use serde_json::Value;

use crate::catalogue::Catalogue;
use crate::expr::{self, FUNCTIONS};
use crate::ini::Ini;
use crate::tree::{Finding, Parsed, Tree, finding};

pub const INI: &str = "deploy/observability/grafana/grafana.ini";
const DATASOURCES: &str = "deploy/observability/grafana/provisioning/datasources/hl-oms.yaml";
const PROVIDERS: &str = "deploy/observability/grafana/provisioning/dashboards/hl-oms.yaml";
const DASHBOARDS: &str = "deploy/observability/grafana/dashboards/";
/// The install map's sources of the dashboards and of the provisioning
/// files (under `deploy/observability/`).
const DASHBOARD_SRC: &str = "grafana/dashboards/";
const PROVISIONING_SRC: &str = "grafana/provisioning/";
/// The unit that starts Grafana, and its one command (ADR-035 D2).
const UNIT: &str = "grafana.service";
const EXEC: &str = "/opt/grafana/bin/grafana server --homepath /opt/grafana --config /etc/hl-oms-obs/grafana/grafana.ini";

/// G1: the address in the repository. RFC 5737 TEST-NET-1 is never
/// assigned to this PC, so Grafana refuses to start until the operator
/// writes this PC's Tailscale address (100.64.0.0/10): refuse rather than
/// listen on every interface, which an empty or missing `http_addr` does.
const PLACEHOLDER: &str = "192.0.2.1";

/// G2: sections whose `enabled` must be `false`: Grafana's own alerting
/// (alerts are vmalert's and Alertmanager's, design table 8-5), access
/// without a login, and Grafana's own `/metrics`, which needs no login on a
/// listener reachable through Tailscale and is on by default (ADR-047).
const OFF: &[&str] = &["unified_alerting", "auth.anonymous", "metrics"];
/// G2: the only keys `grafana.ini` may set. Grafana has more login paths
/// than `[auth.anonymous]` (`[auth.proxy]` logs in anyone who sends a
/// header, OAuth sections, embedding) and the check reads only what it
/// names, so any other key is a finding (U20a3 review 1 N1).
const INI_KEYS: &[(&str, &str)] = &[
    ("server", "http_addr"),
    ("server", "http_port"),
    ("paths", "data"),
    ("paths", "plugins"),
    ("paths", "provisioning"),
    ("security", "admin_password"),
    ("security", "disable_gravatar"),
    ("auth.anonymous", "enabled"),
    ("metrics", "enabled"),
    ("unified_alerting", "enabled"),
    ("alerting", "enabled"),
    ("analytics", "reporting_enabled"),
    ("analytics", "check_for_updates"),
    ("analytics", "check_for_plugin_updates"),
    ("news", "news_feed_enabled"),
    ("plugins", "preinstall_disabled"),
    ("plugins", "public_key_retrieval_disabled"),
    ("log", "mode"),
];

/// G3: the admin password is read from a file under `/etc/` (mode 0640,
/// group `hlobs`, created by the operator); the repository holds the path
/// only.
const SECRET_FILE: (&str, &str) = ("$__file{/etc/", "}");

/// G4: the two datasources, exactly: name, uid, type, URL (the listeners
/// of `victoriametrics.service` and `victorialogs.service`, U8), default.
/// Both are read by Grafana's server (`access: proxy`): a browser on the
/// iPhone cannot reach 127.0.0.1 of this PC. Not editable in the UI. No
/// other key: credentials and plugin settings stay out of the file.
const SOURCES: &[(&str, &str, &str, &str, bool)] = &[
    (
        "VictoriaMetrics",
        "vm",
        "prometheus",
        "http://127.0.0.1:8428",
        true,
    ),
    (
        "VictoriaLogs",
        "vl",
        "victoriametrics-logs-datasource",
        "http://127.0.0.1:9428",
        false,
    ),
];
const SOURCE_KEYS: &[&str] = &[
    "name",
    "uid",
    "type",
    "access",
    "url",
    "isDefault",
    "editable",
];
/// G4, G5: the provisioning format and the top-level keys of each file.
const API_VERSION: u64 = 1;
const SOURCES_TOP: &[&str] = &["apiVersion", "datasources"];
const PROVIDERS_TOP: &[&str] = &["apiVersion", "providers"];
/// G5: the one dashboard provider: files, not deleted from the UI, not
/// saved from the UI (the repository is the only source).
const PROVIDER_KEYS: &[&str] = &[
    "name",
    "type",
    "disableDeletion",
    "allowUiUpdates",
    "options",
];

/// G6: the datasource uids a panel, a target or a variable may name (G4's).
const DATASOURCE_UIDS: &[&str] = &["vm", "vl"];
/// G6, G7: the VictoriaMetrics datasource. Its targets and the variables
/// are MetricsQL; VictoriaLogs targets are LogsQL and are not scanned.
const METRICS_UID: &str = "vm";
/// G6: D3's one text panel: a failed daily job sends `[MON P2]
/// DailyJobFailed` (ADR-043), and the command that shows the failed jobs
/// when Alertmanager or the relay is down (no metric shows an audit date's
/// write error after the push, a failed verify, a killed archiver run, an
/// export's lake or schema error; no exporter of unit state exists).
const SYSTEM_UID: &str = "d3-system";
const FAILED_JOBS_TITLE: &str = "매일 도는 작업이 실패했을 때";
const FAILED_JOBS_ALERT: &str = "[MON P2] DailyJobFailed";
const FAILED_JOBS_COMMAND: &str =
    "systemctl list-units --failed 'md-*' 'crypto-lake-audit*' 'oms-export*' 'macro.service'";
/// G8: the dashboards of design §8.4 (uid, title: the one question each
/// answers).
const BOARDS: &[(&str, &str)] = &[
    (TRADING_UID, "D1 거래: 지금 한도까지 얼마나 남았나"),
    (
        HEALTH_UID,
        "D2 시세 수집 감시: 수집이 비거나 늦는 곳이 있나",
    ),
    ("d3-system", "D3 시스템: 서비스가 살아 있고 자원이 남았나"),
    (EVENTS_UID, "D4 사건 타임라인: 무슨 일이 어떤 순서로 있었나"),
    (
        MARKET_UID,
        "D5 시세 데이터: 종목의 스프레드와 호가는 어떤가",
    ),
    (
        PIPELINE_UID,
        "D6 하루 데이터 파이프라인: 어제 데이터가 다 저장되고 검증됐나",
    ),
    ("d7-lake-dag", "D7 레이크 DAG: 어느 작업이 멈췄나"),
];
/// D6: the daily pipeline (ADR-045).
const PIPELINE_UID: &str = "d6-pipeline";
/// G8: D1's answer to its question (design §8.4 "각 값 옆에 한도와 거리"):
/// one table with exactly these targets, every limit beside its distance by
/// `kind` and `symbol`.
const TRADING_UID: &str = "d1-trading";
const LIMITS_TITLE: &str = "한도와 거리";
const LIMIT_TARGETS: &[&str] = &[
    "oms_limit{venue=~\"$venue\"}",
    "oms_limit_distance{venue=~\"$venue\"}",
];
/// G8: the panel's transformations, exactly. Grafana's `merge` joins rows
/// on every field present in all frames; the raw selectors' table frames
/// both carry `__name__` with different values, so it is dropped first
/// (and `Time`, the same instant in both) and the rows join on `venue`,
/// `kind`, `symbol`.
const LIMIT_TRANSFORMS: &str = r#"[
    {"id": "filterFieldsByName", "options": {"exclude": {"names": ["__name__", "Time"]}}},
    {"id": "merge", "options": {}}
]"#;
/// G8, G10: D4's two event panels (orders and fills; holds, kills and
/// mismatches) on VictoriaLogs, each one query of this frame around its
/// list of event kinds: the projector's line per journal event, every
/// field a person needs to tell one event from its repeat after a
/// projector restart (`seq`, `event_index`).
const EVENTS_UID: &str = "d4-events";
const EVENT_PANELS: &[&str] = &["주문·체결", "정지·킬·불일치"];
const EVENT_QUERY: (&str, &str) = (
    "_stream:{service=\"oms\"} venue:=\"$venue\" kind:in(",
    ") | fields _time, seq, event_index, kind, order_id, wire_id, symbol, side, qty, px, phase, reason, unconfirmed | sort by (_time desc) | limit 1000",
);
const LOGS_UID: &str = "vl";
/// G10: the journal event kinds D4 leaves out, each frequent or periodic,
/// or bookkeeping without a state a person acts on (판단(모델 아님)).
/// With D4's two lists they hold every name of `Event::name` once.
const LEFT_OUT: &[&str] = &[
    "watcher_heartbeat",
    "ref_price_updated",
    "margin_reported",
    "open_orders_swept",
    "positions_verified",
    "status_noted",
    "venue_oid_learned",
    "purged",
    "day_base_set",
];
const EVENT_RS: &str = "crates/oms-core/src/event.rs";
/// G8: panels that show the value an alert compares with its threshold,
/// so the panel and the alert cannot drift apart: (dashboard uid, alert,
/// threshold, the dashboard's variable filter put first in each selector).
/// D3: `LakeAuditFailed`, new failures in 26 h. D2: `MdTopicsStale`, the
/// share of stale order-book topics per market and channel;
/// `MdReconnectsHigh` and `MdGapsHigh`, the 10-minute sums per market over
/// every channel (ADR-044). D6: `LakeNotAudited`, the sealed files without
/// a verify result (ADR-045).
const PINNED: &[(&str, &str, &str, &str)] = &[
    (SYSTEM_UID, "LakeAuditFailed", " > 0", ""),
    (PIPELINE_UID, "LakeNotAudited", " > 0", VENUE_FILTER),
    (HEALTH_UID, "MdTopicsStale", " > 0.1", VENUE_FILTER),
    (HEALTH_UID, "MdReconnectsHigh", " > 10", VENUE_FILTER),
    (HEALTH_UID, "MdGapsHigh", " > 20", VENUE_FILTER),
];
const VENUE_FILTER: &str = "venue=~\"$venue\"";
/// G8 (ADR-046): D6's goal stat reads `LakeDailyIncomplete`'s age term
/// (its expression before ` > `, the venue matcher replaced by the
/// dashboard's filter), and the built-through date its series and window
/// (that term without `time() - `).
const DAILY_GOAL: (&str, &str, &str) = (
    "LakeDailyIncomplete",
    "어제 데이터 완료",
    "L1이 만들어진 마지막 날짜",
);
/// G8: D2's table of the oldest topics among those `MdTopicsStale` counts,
/// so it names the alert's cause: the selector takes the venue filter and
/// the alert's channel matcher. Over every channel, quiet trade channels
/// (always past 60 s) would fill the rows (ADR-044).
const STALE_CAUSE: (&str, (&str, &str)) = (
    "MdTopicsStale",
    (
        "topk(20, max by (venue, market, symbol, channel) (md_last_msg_age_s{venue=~\"$venue\"",
        "}))",
    ),
);
/// G8: D3's memory panel divides each scraped component's memory by its
/// unit's `MemoryMax` (rule U6), one term per scrape job.
const MEMORY_METRIC: &str = "process_resident_memory_bytes";
/// G8 (ADR-047): and the collector's cgroup memory by its cgroup limit, the
/// value `ObsMemoryNearCap`'s collector term compares with 0.9.
const COLLECTOR_MEMORY: &str = "md_collector_memory_bytes / md_collector_memory_max_bytes";

/// G11 (ADR-044): D2 answers whether collection is healthy and must not grow
/// with the number of symbols (hundreds planned): no symbol variable, and
/// every selector of a metric with a symbol label (in the catalogue) is
/// inside an aggregation that drops it, or the expression is a bounded
/// table. D6's content rows (ADR-046) follow the same rule. D5
/// shows market data: its time series draw only the chosen symbols (the
/// symbol variable has no "All"), its tables over all symbols are bounded.
const HEALTH_UID: &str = "d2-market-data";
const MARKET_UID: &str = "d5-market-data";
const SYMBOL: &str = "symbol";
/// D5's symbol filter, the matcher every selector of a D5 time series has.
const SYMBOL_FILTER: (&str, &str, &str) = ("symbol", "=~", "$symbol");
/// A bounded table: the whole expression is one of these with N at most
/// `TOP_MAX`, in a table panel, on an instant query and not also a range
/// query (a range query keeps the top N of every step, so up to every
/// symbol over the time range; Grafana runs both when both are set).
const BOUNDED: &[&str] = &["topk", "bottomk"];
const TOP_MAX: u64 = 20;

/// The alert's expression with the dashboard's filter put first in each
/// selector: inside its braces, or as braces before the range of a bare
/// selector (`m[10m]`). Every pinned alert's selectors are all of one kind.
fn with_filter(e: &str, filter: &str) -> String {
    if filter.is_empty() {
        e.to_string()
    } else if e.contains('{') {
        e.replace('{', &format!("{{{filter}, "))
    } else {
        e.replace('[', &format!("{{{filter}}}["))
    }
}

/// G9: where Grafana keeps its data and plugins (ADR-035 D1).
const DATA_DISK: &str = "/mnt/nvme/";
const DATA_KEYS: &[&str] = &["data", "plugins"];

/// A canonical dotted IPv4 address in 100.64.0.0/10, the range Tailscale
/// assigns from.
fn tailscale(addr: &str) -> bool {
    let octets: Option<Vec<u8>> = addr
        .split('.')
        .map(|o| o.parse::<u8>().ok().filter(|n| n.to_string() == o))
        .collect();
    matches!(octets.as_deref(), Some([100, b, _, _]) if (64..128).contains(b))
}

/// An absolute path under `DATA_DISK` with no empty, `.` or `..` segment.
fn on_data_disk(path: &str) -> bool {
    path.strip_prefix(DATA_DISK).is_some_and(|rest| {
        rest.split('/')
            .all(|s| !s.is_empty() && s != "." && s != "..")
    })
}

pub fn check(t: &Tree, p: &Parsed, cat: &Catalogue, out: &mut Vec<Finding>) {
    let boards: Vec<(&str, &Value)> = p
        .json
        .iter()
        .filter(|(k, _)| k.starts_with(DASHBOARDS))
        .map(|(k, v)| (k.as_str(), v))
        .collect();
    g6_panels(&boards, out);
    g7_expressions(&boards, cat, out);
    if let Some(lists) = g8_boards(p, &boards, out) {
        g10_event_kinds(t, &lists, out);
    }
    g11_scale(&boards, cat, out);
    let Some(ini) = p.ini.get(INI) else {
        finding(out, INI, "G1", "missing");
        return;
    };
    g1_listener(p, ini, out);
    g2_off(ini, out);
    g3_admin_password(ini, out);
    g4_datasources(p, out);
    g5_provider(p, ini, out);
    g9_data(ini, out);
}

fn g1_listener(p: &Parsed, ini: &Ini, out: &mut Vec<Finding>) {
    let addr = ini.values("server", "http_addr");
    let ok = matches!(addr[..], [a] if a == PLACEHOLDER || tailscale(a));
    if !ok {
        finding(
            out,
            INI,
            "G1",
            format!(
                "[server] http_addr must be given once, {PLACEHOLDER} or this PC's Tailscale address in 100.64.0.0/10 (found {addr:?})"
            ),
        );
    }
    // Grafana reads `GF_<SECTION>_<KEY>` variables and `cfg:` arguments
    // over its file, and `grafana server` has flags that do the same
    // (`--configOverrides`) or open a listener (`--profile-addr`): the
    // check reads only the file, so the unit sets no such variable and has
    // exactly the one command.
    for u in p.units.iter().filter(|u| u.name == UNIT) {
        let mut exec = Vec::new();
        for (_, k, v) in u.ini.entries.iter().filter(|(s, _, _)| s == "Service") {
            if k.ends_with("Environment") && v.contains("GF_") {
                finding(
                    out,
                    &u.path,
                    "G1",
                    format!("{k}: no GF_* variable (settings only in grafana.ini)"),
                );
            }
            if k.starts_with("Exec") {
                exec.push((k.as_str(), v.as_str()));
            }
        }
        if exec != [("ExecStart", EXEC)] {
            finding(
                out,
                &u.path,
                "G1",
                format!(
                    "the one Exec line must be ExecStart={EXEC} (found {} Exec lines or another command)",
                    exec.len()
                ),
            );
        }
    }
}

fn g2_off(ini: &Ini, out: &mut Vec<Finding>) {
    for (section, key, _) in &ini.entries {
        if !INI_KEYS.contains(&(section.as_str(), key.as_str())) {
            // Not the value: it may be a secret.
            finding(
                out,
                INI,
                "G2",
                format!("[{section}] {key}: not one of the keys grafana.ini may set"),
            );
        }
    }
    for section in OFF {
        let v = ini.values(section, "enabled");
        if v != ["false"] {
            finding(
                out,
                INI,
                "G2",
                format!("[{section}] enabled must be false, given once (found {v:?})"),
            );
        }
    }
}

fn g3_admin_password(ini: &Ini, out: &mut Vec<Finding>) {
    let v = ini.values("security", "admin_password");
    let ok = matches!(v[..], [value] if value
        .strip_prefix(SECRET_FILE.0)
        .and_then(|rest| rest.strip_suffix(SECRET_FILE.1))
        .is_some_and(|path| !path.contains('}') && !path.contains(char::is_whitespace)
            && path.split('/').all(|s| !s.is_empty() && s != "." && s != "..")));
    if !ok {
        // Not the value: it may be the password itself.
        finding(
            out,
            INI,
            "G3",
            "[security] admin_password must be given once as $__file{/etc/<path>} (the value is missing or is no such reference)",
        );
    }
}

fn keys_within(v: &Value, allowed: &[&str]) -> bool {
    v.as_object()
        .is_some_and(|m| m.keys().all(|k| allowed.contains(&k.as_str())))
}

fn g4_datasources(p: &Parsed, out: &mut Vec<Finding>) {
    let Some(doc) = p.json.get(DATASOURCES) else {
        finding(out, DATASOURCES, "G4", "missing");
        return;
    };
    if doc.get("apiVersion").and_then(Value::as_u64) != Some(API_VERSION)
        || !keys_within(doc, SOURCES_TOP)
    {
        finding(
            out,
            DATASOURCES,
            "G4",
            format!("the file must hold apiVersion {API_VERSION} and datasources only"),
        );
    }
    let list: Vec<&Value> = doc
        .get("datasources")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .collect();
    if list.len() != SOURCES.len() {
        finding(
            out,
            DATASOURCES,
            "G4",
            format!(
                "exactly {} datasources (found {})",
                SOURCES.len(),
                list.len()
            ),
        );
    }
    for &(name, uid, kind, url, default) in SOURCES {
        let found: Vec<&&Value> = list
            .iter()
            .filter(|d| d.get("uid").and_then(Value::as_str) == Some(uid))
            .collect();
        let ok = match found[..] {
            [d] => {
                let s = |k: &str| d.get(k).and_then(Value::as_str);
                s("name") == Some(name)
                    && s("type") == Some(kind)
                    && s("url") == Some(url)
                    && s("access") == Some("proxy")
                    && d.get("isDefault").map_or(Some(false), Value::as_bool) == Some(default)
                    && d.get("editable").and_then(Value::as_bool) == Some(false)
                    && keys_within(d, SOURCE_KEYS)
            }
            _ => false,
        };
        if !ok {
            finding(
                out,
                DATASOURCES,
                "G4",
                format!(
                    "datasource uid {uid} once: name {name}, type {kind}, url {url}, access proxy, isDefault {default}, editable false, keys {SOURCE_KEYS:?} only"
                ),
            );
        }
    }
}

fn g5_provider(p: &Parsed, ini: &Ini, out: &mut Vec<Finding>) {
    let entries = crate::units::install_entries(p, &mut Vec::new());
    let parent = |dst: &str| dst.rsplit_once('/').map(|(d, _)| d.to_string());
    // Every dashboard is installed into one directory, the provider's.
    let dirs: std::collections::BTreeSet<Option<String>> = entries
        .iter()
        .filter(|(src, _, _)| src.starts_with(DASHBOARD_SRC))
        .map(|(_, dst, _)| parent(dst))
        .collect();
    let Some(doc) = p.json.get(PROVIDERS) else {
        finding(out, PROVIDERS, "G5", "missing");
        return;
    };
    let providers: Vec<&Value> = doc
        .get("providers")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .collect();
    let ok = doc.get("apiVersion").and_then(Value::as_u64) == Some(API_VERSION)
        && keys_within(doc, PROVIDERS_TOP)
        && match providers[..] {
            [pr] => {
                let path = pr
                    .get("options")
                    .filter(|o| keys_within(o, &["path"]))
                    .and_then(|o| o.get("path"))
                    .and_then(Value::as_str);
                pr.get("type").and_then(Value::as_str) == Some("file")
                    && pr.get("disableDeletion").and_then(Value::as_bool) == Some(true)
                    && pr.get("allowUiUpdates").and_then(Value::as_bool) == Some(false)
                    && keys_within(pr, PROVIDER_KEYS)
                    && path.is_some()
                    && dirs.len() == 1
                    && dirs.iter().all(|d| d.as_deref() == path)
            }
            _ => false,
        };
    if !ok {
        finding(
            out,
            PROVIDERS,
            "G5",
            format!(
                "one file provider: disableDeletion true, allowUiUpdates false, options.path = the directory every dashboard installs to (found {dirs:?})"
            ),
        );
    }
    // Grafana reads its provisioning files below `[paths] provisioning`.
    let prov = ini.values("paths", "provisioning");
    let ok = match prov[..] {
        [dir] => entries
            .iter()
            .filter(|(src, _, _)| src.starts_with(PROVISIONING_SRC))
            .all(|(src, dst, _)| *dst == format!("{dir}/{}", &src[PROVISIONING_SRC.len()..])),
        _ => false,
    };
    if !ok {
        finding(
            out,
            INI,
            "G5",
            format!(
                "[paths] provisioning must be given once and be where the provisioning files install (found {prov:?})"
            ),
        );
    }
}

fn ds_uid(v: &Value) -> Option<&str> {
    v.get("datasource")?.as_object()?.get("uid")?.as_str()
}

/// Every panel of a dashboard, the panels of its rows included (the JSON
/// is a finite tree: each panel is visited once).
fn panels(d: &Value) -> Vec<&Value> {
    let mut all = Vec::new();
    let mut todo: Vec<&Value> = d
        .get("panels")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .collect();
    while let Some(p) = todo.pop() {
        all.push(p);
        todo.extend(
            p.get("panels")
                .and_then(Value::as_array)
                .into_iter()
                .flatten(),
        );
    }
    all
}

fn targets(p: &Value) -> Vec<&Value> {
    p.get("targets")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .collect()
}

fn variables(d: &Value) -> Vec<&Value> {
    d.get("templating")
        .and_then(|t| t.get("list"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .collect()
}

/// A variable's query: the object form of Grafana 13 or the older string.
fn variable_query(v: &Value) -> Option<&str> {
    match v.get("query")? {
        Value::String(q) => Some(q),
        q => q.get("query")?.as_str(),
    }
}

fn panel_type(p: &Value) -> &str {
    p.get("type").and_then(Value::as_str).unwrap_or("")
}

fn g6_panels(boards: &[(&str, &Value)], out: &mut Vec<Finding>) {
    let mut uids = BTreeSet::new();
    for &(path, d) in boards {
        let uid = d.get("uid").and_then(Value::as_str).unwrap_or("");
        if uid.is_empty() || !uids.insert(uid) {
            finding(
                out,
                path,
                "G6",
                format!("uid {uid:?} must be set and unique"),
            );
        }
        let mut texts = Vec::new();
        for p in panels(d) {
            let title = p.get("title").and_then(Value::as_str).unwrap_or("");
            if title.is_empty() {
                finding(out, path, "G6", "every panel needs a title");
            }
            let kind = panel_type(p);
            if kind == "text" || kind == "row" {
                if kind == "text" {
                    texts.push(p);
                }
                if (kind == "text" && p.get("datasource").is_some()) || !targets(p).is_empty() {
                    finding(
                        out,
                        path,
                        "G6",
                        format!("{title}: a {kind} panel has no datasource and no target"),
                    );
                }
                continue;
            }
            let ds = ds_uid(p).filter(|u| DATASOURCE_UIDS.contains(u));
            if ds.is_none() {
                finding(
                    out,
                    path,
                    "G6",
                    format!(
                        "{title}: the panel's datasource uid must be one of {DATASOURCE_UIDS:?}"
                    ),
                );
            }
            let ts = targets(p);
            if ts.is_empty() {
                finding(out, path, "G6", format!("{title}: no target"));
            }
            for t in ts {
                let e = t.get("expr").and_then(Value::as_str).unwrap_or("");
                if ds.is_none() || ds_uid(t) != ds || e.trim().is_empty() {
                    finding(
                        out,
                        path,
                        "G6",
                        format!(
                            "{title}: every target needs the panel's datasource uid and a non-empty expr"
                        ),
                    );
                }
            }
        }
        for v in variables(d) {
            let name = v.get("name").and_then(Value::as_str).unwrap_or("");
            if v.get("type").and_then(Value::as_str) != Some("query")
                || ds_uid(v) != Some(METRICS_UID)
                || variable_query(v).is_none_or(|q| q.trim().is_empty())
            {
                finding(
                    out,
                    path,
                    "G6",
                    format!(
                        "variable {name}: a query variable on datasource {METRICS_UID} with a query"
                    ),
                );
            }
        }
        if uid == SYSTEM_UID {
            let ok = matches!(texts[..], [t] if t.get("title").and_then(Value::as_str)
                == Some(FAILED_JOBS_TITLE)
                && t.get("options")
                    .and_then(|o| o.get("content"))
                    .and_then(Value::as_str)
                    .is_some_and(|c| c.contains(FAILED_JOBS_COMMAND) && c.contains(FAILED_JOBS_ALERT)));
            if !ok {
                finding(
                    out,
                    path,
                    "G6",
                    format!(
                        "{SYSTEM_UID} must have exactly one text panel, {FAILED_JOBS_TITLE:?}, holding {FAILED_JOBS_ALERT} and {FAILED_JOBS_COMMAND}"
                    ),
                );
            }
        }
    }
}

/// `label_values(<selector>, <label>)`: the selector and the label.
fn label_values(q: &str) -> Option<(&str, &str)> {
    let inner = q.trim().strip_prefix("label_values(")?.strip_suffix(')')?;
    let (sel, label) = inner.rsplit_once(',')?;
    let label = label.trim();
    let ident = !label.is_empty() && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    ident.then_some((sel.trim(), label))
}

/// Rules R1, R3 and R4 of the rule files, for one dashboard expression.
fn scan_findings(s: &expr::Scan, cat: &Catalogue) -> Vec<String> {
    let mut f = Vec::new();
    for n in s.names.iter().filter(|n| !cat.has(n)) {
        f.push(format!("{n} is in no part of the metric catalogue"));
    }
    for l in s.labels.iter().filter(|l| !cat.knows_label(l)) {
        f.push(format!("label {l} is a label of no catalogue entry"));
    }
    for x in s
        .functions
        .iter()
        .filter(|x| !FUNCTIONS.contains(&x.as_str()))
    {
        f.push(format!("function {x} is not allowed"));
    }
    f.extend(s.errors.iter().cloned());
    f
}

fn g7_expressions(boards: &[(&str, &Value)], cat: &Catalogue, out: &mut Vec<Finding>) {
    for &(path, d) in boards {
        for p in panels(d) {
            let title = p.get("title").and_then(Value::as_str).unwrap_or("");
            for t in targets(p)
                .into_iter()
                .filter(|t| ds_uid(t) == Some(METRICS_UID))
            {
                let target_expr = t.get("expr").and_then(Value::as_str).unwrap_or("");
                let s = expr::scan(target_expr);
                for f in scan_findings(&s, cat) {
                    finding(out, path, "G7", format!("{title}: {f}"));
                }
            }
        }
        for v in variables(d) {
            let name = v.get("name").and_then(Value::as_str).unwrap_or("");
            let q = variable_query(v).unwrap_or("");
            let Some((sel, label)) = label_values(q) else {
                finding(
                    out,
                    path,
                    "G7",
                    format!("variable {name}: the query must be label_values(<metric>, <label>)"),
                );
                continue;
            };
            let s = expr::scan(sel);
            let mut f = scan_findings(&s, cat);
            match (&s.names[..], &s.functions[..]) {
                ([m], []) => {
                    let has = cat.metrics.get(m).is_some_and(|(_, l)| l.contains(label));
                    if cat.has(m) && !has {
                        f.push(format!("{m} has no label {label}"));
                    }
                }
                _ => f.push("label_values names one metric selector".to_string()),
            }
            for f in f {
                finding(out, path, "G7", format!("variable {name}: {f}"));
            }
        }
    }
}

/// G8, and the kind lists of D4's event panels when their frame is right.
fn g8_boards(
    p: &Parsed,
    boards: &[(&str, &Value)],
    out: &mut Vec<Finding>,
) -> Option<Vec<Vec<String>>> {
    let uid = |d: &Value| d.get("uid").and_then(Value::as_str).map(str::to_string);
    for &(want_uid, want_title) in BOARDS {
        let found: Vec<&&Value> = boards
            .iter()
            .map(|(_, d)| d)
            .filter(|d| uid(d).as_deref() == Some(want_uid))
            .collect();
        let ok =
            matches!(found[..], [d] if d.get("title").and_then(Value::as_str) == Some(want_title));
        if !ok {
            finding(
                out,
                DASHBOARDS,
                "G8",
                format!("dashboard {want_uid} must exist once with title {want_title:?}"),
            );
        }
    }
    let board_exprs = |want_uid: &str| -> Option<(&str, Vec<String>)> {
        let &(path, d) = boards
            .iter()
            .find(|(_, d)| uid(d).as_deref() == Some(want_uid))?;
        let exprs = panels(d)
            .into_iter()
            .flat_map(targets)
            .filter_map(|t| t.get("expr").and_then(Value::as_str))
            .map(crate::rules::norm)
            .collect();
        Some((path, exprs))
    };
    // The panel follows the alert's current expression. A changed
    // `LakeAuditFailed` is also rule R7's finding; a missing alert is no
    // finding here (R7 pins `LakeAuditFailed`, nothing pins `MdTopicsStale`).
    let (rules, _) = crate::rules::collect(p);
    let alert = |name: &str| {
        rules
            .iter()
            .find(|r| r.alert() == Some(name))
            .and_then(|r| r.expr())
            .map(crate::rules::norm)
    };
    for &(board, name, threshold, filter) in PINNED {
        let Some((path, exprs)) = board_exprs(board) else {
            continue;
        };
        if let Some(a) = alert(name) {
            let want = with_filter(a.strip_suffix(threshold).unwrap_or(&a), filter);
            // A ratio's numerator is empty, not 0, when no series passes its
            // filter, and Grafana then shows "No data" for a healthy value.
            // The panel may add `or 0 * <denominator>`: 0 while the
            // denominator has series, still empty when it has none.
            let zero_filled = want
                .rsplit_once(" / ")
                .map(|(_, den)| format!("{want} or 0 * {den}"));
            if !exprs.contains(&want) && !zero_filled.is_some_and(|z| exprs.contains(&z)) {
                finding(
                    out,
                    path,
                    "G8",
                    format!("a panel must show {want} ({name} without{threshold})"),
                );
            }
        }
    }
    // D2's table naming the cause of `MdTopicsStale` ranks the topics of
    // the alert's channels only (its first channel matcher).
    if let (Some((path, exprs)), Some(a)) = (board_exprs(HEALTH_UID), alert(STALE_CAUSE.0)) {
        let channel = a.find("channel=").and_then(|i| {
            let m = &a[i..];
            let open = m.find('"')?;
            let close = open + 1 + m[open + 1..].find('"')?;
            Some(&m[..=close])
        });
        let (head, tail) = STALE_CAUSE.1;
        let want = match channel {
            Some(c) => format!("{head}, {c}{tail}"),
            None => format!("{head}{tail}"),
        };
        if !exprs.contains(&want) {
            finding(
                out,
                path,
                "G8",
                format!("a table must show {want} (the topics {} counts)", STALE_CAUSE.0),
            );
        }
    }
    let board = |want_uid: &str| -> Option<(&str, &Value)> {
        boards
            .iter()
            .find(|(_, d)| uid(d).as_deref() == Some(want_uid))
            .copied()
    };
    // An alert without its age term is rule R6's finding.
    let goal_alert = alert(DAILY_GOAL.0).and_then(|a| Some(a.split_once(" > ")?.0.to_string()));
    if let (Some((path, d)), Some(head)) = (board(PIPELINE_UID), goal_alert) {
        let (name, goal, through) = DAILY_GOAL;
        let age = venue_filtered(&head);
        let series = age.strip_prefix("time() - ").unwrap_or(&age).to_string();
        for (title, term) in [(goal, &age), (through, &series)] {
            let found: Vec<&Value> = panels(d)
                .into_iter()
                .filter(|x| x.get("title").and_then(Value::as_str) == Some(title))
                .collect();
            let ok = matches!(found[..], [x] if targets(x).iter().any(|t| {
                crate::rules::norm(t.get("expr").and_then(Value::as_str).unwrap_or(""))
                    .contains(term.as_str())
            }));
            if !ok {
                finding(
                    out,
                    path,
                    "G8",
                    format!("one panel {title:?} must read {term} (as {name})"),
                );
            }
        }
    }
    if let Some((path, d)) = board(TRADING_UID) {
        let found: Vec<&Value> = panels(d)
            .into_iter()
            .filter(|x| x.get("title").and_then(Value::as_str) == Some(LIMITS_TITLE))
            .collect();
        let transforms: Value = serde_json::from_str(LIMIT_TRANSFORMS).expect("LIMIT_TRANSFORMS");
        let ok = matches!(found[..], [x] if panel_type(x) == "table"
            && targets(x)
                .iter()
                .map(|t| crate::rules::norm(t.get("expr").and_then(Value::as_str).unwrap_or("")))
                .eq(LIMIT_TARGETS.iter().map(|e| e.to_string()))
            && x.get("transformations") == Some(&transforms));
        if !ok {
            finding(
                out,
                path,
                "G8",
                format!(
                    "one table panel {LIMITS_TITLE:?} with exactly the targets {LIMIT_TARGETS:?} and the transformations {transforms}"
                ),
            );
        }
    }
    let mut lists = None;
    if let Some((path, d)) = board(EVENTS_UID) {
        let mut got = Vec::new();
        for title in EVENT_PANELS {
            let found: Vec<&Value> = panels(d)
                .into_iter()
                .filter(|x| x.get("title").and_then(Value::as_str) == Some(*title))
                .collect();
            let list = match found[..] {
                [x] if ds_uid(x) == Some(LOGS_UID) => match &targets(x)[..] {
                    [t] => kind_list(t.get("expr").and_then(Value::as_str).unwrap_or("")),
                    _ => None,
                },
                _ => None,
            };
            match list {
                Some(l) => got.push(l),
                None => finding(
                    out,
                    path,
                    "G8",
                    format!(
                        "one {LOGS_UID} panel {title:?} with one query {}<kinds>{}",
                        EVENT_QUERY.0, EVENT_QUERY.1
                    ),
                ),
            }
        }
        if got.len() == EVENT_PANELS.len() {
            lists = Some(got);
        }
    }
    let Some((path, exprs)) = board_exprs(SYSTEM_UID) else {
        return lists;
    };
    let want: BTreeSet<String> = crate::rules::SCRAPE_JOBS
        .iter()
        .filter_map(|job| {
            let unit = format!("{job}.service");
            let cap = crate::units::MEMORY_MAX
                .iter()
                .find(|(n, _)| *n == unit)
                .and_then(|(_, c)| crate::units::size(c))?;
            Some(format!("{MEMORY_METRIC}{{job=\"{job}\"}} / {cap}"))
        })
        .collect();
    let mem: Vec<&String> = exprs.iter().filter(|e| e.contains(MEMORY_METRIC)).collect();
    let ok = matches!(mem[..], [e] if e.split(" or ").map(str::to_string).collect::<BTreeSet<_>>() == want);
    if !ok {
        finding(
            out,
            path,
            "G8",
            format!(
                "one panel target must be exactly the terms {want:?} (each scraped component's memory over its unit's MemoryMax)"
            ),
        );
    }
    if !exprs.iter().any(|e| *e == COLLECTOR_MEMORY) {
        finding(
            out,
            path,
            "G8",
            format!(
                "one panel target must be exactly {COLLECTOR_MEMORY} (the value of {}'s collector term)",
                crate::rules::COLLECTOR_MEMORY_TERM
            ),
        );
    }
    lists
}

/// An alert's per-venue term with its `venue="<v>"` matchers replaced by
/// the dashboard's venue filter.
fn venue_filtered(term: &str) -> String {
    let mut out = String::new();
    let mut rest = term;
    while let Some(i) = rest.find("venue=\"") {
        out.push_str(&rest[..i]);
        let after = &rest[i + "venue=\"".len()..];
        match after.find('"') {
            Some(j) => {
                out.push_str(VENUE_FILTER);
                rest = &after[j + 1..];
            }
            None => {
                out.push_str(&rest[i..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

/// The event kinds of a D4 query in `EVENT_QUERY`'s frame; `None` when the
/// frame differs.
fn kind_list(e: &str) -> Option<Vec<String>> {
    let rest = crate::rules::norm(e);
    let rest = rest.strip_prefix(EVENT_QUERY.0)?;
    let (list, tail) = rest.split_once(')')?;
    let tail = format!("){tail}");
    (tail == EVENT_QUERY.1).then(|| list.split(',').map(|k| k.trim().to_string()).collect())
}

/// The names of `Event::name`: the `"<name>"` after `=>` in each arm of
/// `pub fn name(&self)` of `impl Event` (not `impl Input`, whose names
/// are inputs).
fn event_names(text: &str) -> Option<Vec<String>> {
    let body = &text[text.find("\nimpl Event {")?..];
    let body = &body[body.find("pub fn name(&self)")?..];
    let body = &body[..body.find("\n    }\n")?];
    let names = body
        .lines()
        .filter_map(|l| l.split_once("=> \"")?.1.split_once('"'))
        .map(|(name, _)| name.to_string())
        .collect();
    Some(names)
}

/// The G10 partition: every event kind is in exactly one of `lists` (D4's
/// two panels and `LEFT_OUT`), and every listed name is an event kind.
fn kind_partition(events: &[String], lists: &[Vec<String>]) -> Vec<String> {
    let listed: Vec<&String> = lists.iter().flatten().collect();
    let mut out = Vec::new();
    for e in events {
        let n = listed.iter().filter(|k| **k == e).count();
        if n != 1 {
            out.push(format!(
                "{e} is in {n} of D4's two event lists and the left-out list (exactly one)"
            ));
        }
    }
    for k in listed {
        if !events.contains(k) {
            out.push(format!("{k} is no event kind of Event::name"));
        }
    }
    out
}

fn g10_event_kinds(t: &Tree, panel_lists: &[Vec<String>], out: &mut Vec<Finding>) {
    let Some(events) = t.files.get(EVENT_RS).and_then(|s| event_names(s)) else {
        finding(
            out,
            EVENT_RS,
            "G10",
            "no `pub fn name(&self)` in `impl Event` to read the event kinds from",
        );
        return;
    };
    let mut lists = panel_lists.to_vec();
    lists.push(LEFT_OUT.iter().map(|s| s.to_string()).collect());
    for text in kind_partition(&events, &lists) {
        finding(out, &format!("{DASHBOARDS}d4-events.json"), "G10", text);
    }
}

/// N of a target whose whole expression is `topk(N, …)` or `bottomk(N, …)`.
fn bounded(e: &str) -> Option<u64> {
    let f = expr::outer_call(e)?;
    if !BOUNDED.contains(&f.as_str()) {
        return None;
    }
    let args = e.trim().strip_prefix(f.as_str())?.trim_start().strip_prefix('(')?;
    args.split_once(',')?.0.trim().parse().ok()
}

/// G11 for one target of D2 or D5. `chosen`: D5, whose time series filter
/// the chosen symbols; D2 aggregates the symbol away.
fn scale_findings(panel: &Value, t: &Value, chosen: bool, cat: &Catalogue) -> Vec<String> {
    let e = t.get("expr").and_then(Value::as_str).unwrap_or("");
    if let Some(n) = bounded(e) {
        let ok = (1..=TOP_MAX).contains(&n)
            && panel_type(panel) == "table"
            && t.get("instant").and_then(Value::as_bool) == Some(true)
            && t.get("range").and_then(Value::as_bool) != Some(true);
        return if ok {
            Vec::new()
        } else {
            vec![format!(
                "{BOUNDED:?} must keep at most {TOP_MAX} rows: N <= {TOP_MAX}, a table panel, an instant query and no range query (found N {n})"
            )]
        };
    }
    // A metric without the label (or unknown: G7) cannot grow with the symbols.
    let per_symbol = |name: &str| cat.metrics.get(name).is_none_or(|(_, l)| l.contains(SYMBOL));
    expr::keeping(e, SYMBOL)
        .into_iter()
        .filter(|(name, _)| per_symbol(name))
        .filter(|(_, m)| {
            !chosen
                || !m.iter().any(|(l, op, v)| {
                    (l.as_str(), op.as_str(), v.as_str()) == SYMBOL_FILTER
                })
        })
        .map(|(name, _)| {
            if chosen {
                format!(
                    "{name} draws every symbol: filter {}{}\"{}\" or make a {BOUNDED:?} table",
                    SYMBOL_FILTER.0, SYMBOL_FILTER.1, SYMBOL_FILTER.2
                )
            } else {
                format!(
                    "{name} keeps the {SYMBOL} label: aggregate it away (by without {SYMBOL}) or make a {BOUNDED:?} table"
                )
            }
        })
        .collect()
}

fn g11_scale(boards: &[(&str, &Value)], cat: &Catalogue, out: &mut Vec<Finding>) {
    for &(path, d) in boards {
        let uid = d.get("uid").and_then(Value::as_str).unwrap_or("");
        let chosen = match uid {
            HEALTH_UID | PIPELINE_UID => false,
            MARKET_UID => true,
            _ => continue,
        };
        for p in panels(d) {
            let title = p.get("title").and_then(Value::as_str).unwrap_or("");
            for t in targets(p)
                .into_iter()
                .filter(|t| ds_uid(t) == Some(METRICS_UID))
            {
                for f in scale_findings(p, t, chosen, cat) {
                    finding(out, path, "G11", format!("{title}: {f}"));
                }
            }
        }
        let symbol_vars: Vec<&Value> = variables(d)
            .into_iter()
            .filter(|v| {
                v.get("name").and_then(Value::as_str) == Some(SYMBOL)
                    || variable_query(v)
                        .and_then(label_values)
                        .is_some_and(|(_, l)| l == SYMBOL)
            })
            .collect();
        if !chosen && !symbol_vars.is_empty() {
            finding(
                out,
                path,
                "G11",
                format!("{uid} must have no variable over the symbols (found {})", symbol_vars.len()),
            );
        }
        let ok = matches!(symbol_vars[..], [v] if v.get("name").and_then(Value::as_str) == Some(SYMBOL)
            && v.get("includeAll").and_then(Value::as_bool) == Some(false));
        if chosen && !ok {
            finding(
                out,
                path,
                "G11",
                format!("{MARKET_UID} has one variable {SYMBOL} over the symbols, with includeAll false"),
            );
        }
    }
}

fn g9_data(ini: &Ini, out: &mut Vec<Finding>) {
    for key in DATA_KEYS {
        let v = ini.values("paths", key);
        if !matches!(v[..], [path] if on_data_disk(path)) {
            finding(
                out,
                INI,
                "G9",
                format!("[paths] {key} must be given once, under {DATA_DISK} (found {v:?})"),
            );
        }
    }
}

// Tests.

use crate::assert_rules;

fn plant(path: &str, from: &str, to: &str, rules: &[&str]) {
    let mut t = Tree::real();
    t.replace(path, from, to);
    assert_rules(&crate::check(&t), rules);
}

const UNIT_PATH: &str = "deploy/observability/systemd/grafana.service";

#[test]
fn grafana_listens_on_the_tailscale_placeholder_only() {
    let line = "http_addr = 192.0.2.1\n";
    // All interfaces in every spelling, loopback, a name, IPv6, and
    // addresses just outside 100.64.0.0/10 or not written canonically.
    for bad in [
        "0.0.0.0",
        "",
        "::",
        "[::]",
        "*",
        "127.0.0.1",
        "localhost",
        "100.128.0.1",
        "100.63.255.255",
        "100.64.0.256",
        "100.064.0.1",
        "100.64.0",
        "100.64.0.1.2",
        "fd7a:115c:a1e0::1",
    ] {
        plant(INI, line, &format!("http_addr = {bad}\n"), &["G1"]);
    }
    // This PC's Tailscale address, written by the operator.
    for good in ["100.64.0.1", "100.127.255.254", "100.101.102.103"] {
        let mut t = Tree::real();
        t.replace(INI, line, &format!("http_addr = {good}\n"));
        let f = crate::check(&t);
        assert!(f.is_empty(), "{good}: {f:?}");
    }
    // Missing (Grafana's default is every interface), or given twice.
    plant(INI, line, "", &["G1"]);
    plant(
        INI,
        line,
        "http_addr = 192.0.2.1\nhttp_addr = 0.0.0.0\n",
        &["G1"],
    );
    // An override the check does not read: the environment of the unit or
    // a `cfg:` argument on its command line.
    let wd = "WorkingDirectory=/opt/grafana\n";
    plant(
        UNIT_PATH,
        wd,
        "WorkingDirectory=/opt/grafana\nEnvironment=GF_SERVER_HTTP_ADDR=0.0.0.0\n",
        &["G1"],
    );
    plant(
        UNIT_PATH,
        wd,
        "WorkingDirectory=/opt/grafana\nEnvironment=\"A=1\" \"GF_AUTH_ANONYMOUS_ENABLED=true\"\n",
        &["G1"],
    );
    plant(
        UNIT_PATH,
        wd,
        "WorkingDirectory=/opt/grafana\nPassEnvironment=GF_SERVER_HTTP_ADDR\n",
        &["G1"],
    );
    plant(
        UNIT_PATH,
        "--config /etc/hl-oms-obs/grafana/grafana.ini\n",
        "--config /etc/hl-oms-obs/grafana/grafana.ini cfg:server.http_addr=0.0.0.0\n",
        &["G1"],
    );
    // Other flags of `grafana server` that change the settings or open a
    // listener, and a second command.
    for extra in [
        " --configOverrides server.http_addr=0.0.0.0",
        " --profile --profile-addr 0.0.0.0",
    ] {
        plant(
            UNIT_PATH,
            "--config /etc/hl-oms-obs/grafana/grafana.ini\n",
            &format!("--config /etc/hl-oms-obs/grafana/grafana.ini{extra}\n"),
            &["G1"],
        );
    }
    plant(
        UNIT_PATH,
        wd,
        "WorkingDirectory=/opt/grafana\nExecStartPost=/opt/grafana/bin/grafana cli admin reset-admin-password x\n",
        &["G1"],
    );
}

#[test]
fn grafana_data_stays_on_the_lake_disk() {
    let data = "data = /mnt/nvme/observability/grafana\n";
    let plugins = "plugins = /mnt/nvme/observability/grafana/plugins\n";
    plant(INI, data, "data = /var/lib/grafana\n", &["G9"]);
    plant(INI, data, "data = /mnt/nvme/../var/lib/grafana\n", &["G9"]);
    plant(INI, data, "data = /mnt/nvmex/grafana\n", &["G9"]);
    plant(INI, data, "", &["G9"]);
    plant(INI, plugins, "plugins = /tmp/plugins\n", &["G9"]);
    plant(
        INI,
        data,
        "data = /mnt/nvme/observability/grafana\ndata = /var/lib/grafana\n",
        &["G9"],
    );
}

#[test]
fn grafana_alerting_and_anonymous_access_are_off() {
    let alerting = "[unified_alerting]\nenabled = false\n";
    let anonymous = "[auth.anonymous]\nenabled = false\n";
    let metrics = "[metrics]\nenabled = false\n";
    for (from, to) in [
        (alerting, "[unified_alerting]\nenabled = true\n"),
        (alerting, "[unified_alerting]\n"),
        (alerting, ""),
        (
            alerting,
            "[unified_alerting]\nenabled = false\n[unified_alerting]\nenabled = true\n",
        ),
        (anonymous, "[auth.anonymous]\nenabled = true\n"),
        (anonymous, "[auth.anonymous]\nenabled = False\n"),
        (anonymous, ""),
        // Another login path, or any key the file does not list: the
        // check reads only the listed keys.
        (
            anonymous,
            "[auth.anonymous]\nenabled = false\n[auth.proxy]\nenabled = true\n",
        ),
        (
            anonymous,
            "[auth.anonymous]\nenabled = false\n[auth.generic_oauth]\nenabled = true\n",
        ),
        (
            anonymous,
            "[auth.anonymous]\nenabled = false\norg_role = Admin\n",
        ),
        (
            "disable_gravatar = true\n",
            "disable_gravatar = true\nallow_embedding = true\n",
        ),
        // Grafana's /metrics without a login on the Tailscale (and Funnel)
        // listener (ADR-047): off, not enabled and not left to the default
        // (`enabled = true`); basic auth for it is not a listed key either.
        (metrics, "[metrics]\nenabled = true\n"),
        (metrics, ""),
        (
            metrics,
            "[metrics]\nenabled = false\nbasic_auth_username = m\n",
        ),
    ] {
        plant(INI, from, to, &["G2"]);
    }
}

#[test]
fn the_admin_password_comes_from_a_file() {
    let line = "admin_password = $__file{/etc/hl-oms/grafana-admin-password}\n";
    for bad in [
        "admin_password = admin\n",
        "admin_password = $__env{GRAFANA_ADMIN}\n",
        "admin_password = $__file{/tmp/grafana-admin-password}\n",
        "admin_password = $__file{/etc/}\n",
        "admin_password = $__file{/etc/../tmp/x}\n",
        "admin_password = $__file{/etc/hl-oms/x} trailing\n",
        "",
    ] {
        plant(INI, line, bad, &["G3"]);
    }
}

use serde_json::json;

/// One planted change to a JSON file.
type Edit = Box<dyn FnOnce(&mut Value)>;

/// The real tree with one JSON file changed through its value.
fn edit(t: &mut Tree, path: &str, f: impl FnOnce(&mut Value)) {
    let mut v: Value = serde_json::from_str(&t.files[path]).unwrap();
    f(&mut v);
    t.set(path, &serde_json::to_string_pretty(&v).unwrap());
}

fn plant_json(path: &str, f: impl FnOnce(&mut Value), rules: &[&str]) {
    let mut t = Tree::real();
    edit(&mut t, path, f);
    assert_rules(&crate::check(&t), rules);
}

fn source_mut<'a>(v: &'a mut Value, uid: &str) -> &'a mut Value {
    v["datasources"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|d| d["uid"] == uid)
        .unwrap_or_else(|| panic!("no datasource {uid}"))
}

#[test]
fn the_datasources_are_vm_and_vl_on_loopback() {
    let cases: Vec<Edit> = vec![
        // Off loopback, another port, another uid or type.
        Box::new(|v| source_mut(v, "vm")["url"] = json!("http://0.0.0.0:8428")),
        Box::new(|v| source_mut(v, "vl")["url"] = json!("http://127.0.0.1:9429")),
        Box::new(|v| source_mut(v, "vm")["uid"] = json!("victoriametrics")),
        Box::new(|v| source_mut(v, "vl")["type"] = json!("loki")),
        // Editable in the UI, or editable by default.
        Box::new(|v| source_mut(v, "vm")["editable"] = json!(true)),
        Box::new(|v| {
            source_mut(v, "vl")
                .as_object_mut()
                .unwrap()
                .remove("editable");
        }),
        // The browser (the iPhone) would query 127.0.0.1 itself.
        Box::new(|v| source_mut(v, "vm")["access"] = json!("direct")),
        // Credentials or extra settings in the file.
        Box::new(|v| source_mut(v, "vm")["secureJsonData"] = json!({"password": "x"})),
        Box::new(|v| source_mut(v, "vm")["basicAuth"] = json!(true)),
        Box::new(|v| source_mut(v, "vl")["jsonData"] = json!({"maxLines": 1000})),
        // The default is VictoriaMetrics.
        Box::new(|v| source_mut(v, "vl")["isDefault"] = json!(true)),
        Box::new(|v| source_mut(v, "vm")["isDefault"] = json!(false)),
        // A third datasource, a missing one, another format, another key.
        Box::new(|v| {
            let mut d = source_mut(v, "vm").clone();
            d["uid"] = json!("vm2");
            d["isDefault"] = json!(false);
            v["datasources"].as_array_mut().unwrap().push(d);
        }),
        Box::new(|v| {
            v["datasources"].as_array_mut().unwrap().pop();
        }),
        Box::new(|v| v["apiVersion"] = json!(2)),
        Box::new(|v| v["deleteDatasources"] = json!([{"name": "x", "orgId": 1}])),
    ];
    for f in cases {
        plant_json(DATASOURCES, f, &["G4"]);
    }
    // The order of the two is free.
    let mut t = Tree::real();
    edit(&mut t, DATASOURCES, |v| {
        v["datasources"].as_array_mut().unwrap().reverse();
    });
    assert_rules(&crate::check(&t), &[]);
}

#[test]
fn the_dashboard_provider_reads_the_installed_dashboards() {
    let provider = |v: &mut Value| v["providers"][0].take();
    let cases: Vec<Edit> = vec![
        Box::new(|v| v["providers"][0]["options"]["path"] = json!("/var/lib/grafana/dashboards")),
        Box::new(|v| v["providers"][0]["allowUiUpdates"] = json!(true)),
        Box::new(|v| {
            v["providers"][0]
                .as_object_mut()
                .unwrap()
                .remove("allowUiUpdates");
        }),
        Box::new(|v| v["providers"][0]["disableDeletion"] = json!(false)),
        Box::new(|v| v["providers"][0]["type"] = json!("git")),
        Box::new(|v| v["providers"][0]["options"]["foldersFromFilesStructure"] = json!(true)),
        Box::new(move |v| {
            let p = provider(v);
            v["providers"] = json!([p.clone(), p]);
        }),
        Box::new(|v| v["providers"] = json!([])),
    ];
    for f in cases {
        plant_json(PROVIDERS, f, &["G5"]);
    }
    // Grafana would look for the provisioning files elsewhere.
    plant(
        INI,
        "provisioning = /etc/hl-oms-obs/grafana/provisioning\n",
        "provisioning = /etc/grafana/provisioning\n",
        &["G5"],
    );
    // A dashboard installed outside the provider's path.
    plant(
        "deploy/observability/install.toml",
        "dst = \"/etc/hl-oms-obs/grafana/dashboards/d3-system.json\"",
        "dst = \"/etc/hl-oms-obs/grafana/other/d3-system.json\"",
        &["U14", "G5"],
    );
}

const D2: &str = "deploy/observability/grafana/dashboards/d2-market-data.json";
const D3: &str = "deploy/observability/grafana/dashboards/d3-system.json";

fn panel_mut<'a>(v: &'a mut Value, title: &str) -> &'a mut Value {
    v["panels"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|p| p["title"] == title)
        .unwrap_or_else(|| panic!("no panel {title}"))
}

fn var_mut<'a>(v: &'a mut Value, name: &str) -> &'a mut Value {
    v["templating"]["list"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|x| x["name"] == name)
        .unwrap_or_else(|| panic!("no variable {name}"))
}

const MSGS: &str = "1초에 받는 데이터 건수 (시장별)";
const QUEUE: &str = "받았지만 아직 저장 못 한 데이터 (연결별)";
const TEXT_TITLE: &str = "매일 도는 작업이 실패했을 때";
const AUDIT_PANEL: &str = "최근 26시간 새 감사 실패";
const MEMORY_PANEL: &str = "메모리 사용률 (상한 대비)";
const STALE_PANEL: &str = "호가가 멈춘 종목 비율";
const GAPS_PANEL: &str = "10분 동안 빠진 데이터 횟수 (시장별)";
const RECONNECTS_PANEL: &str = "10분 동안 다시 연결한 횟수";

#[test]
fn a_dashboard_panel_with_an_unknown_datasource_fails() {
    let cases: Vec<Edit> = vec![
        // A panel or a target on a datasource that is not provisioned, by
        // name, mixed, or left to Grafana's default.
        Box::new(|v| panel_mut(v, MSGS)["datasource"]["uid"] = json!("prom")),
        Box::new(|v| panel_mut(v, MSGS)["targets"][0]["datasource"]["uid"] = json!("x")),
        Box::new(|v| panel_mut(v, MSGS)["datasource"] = json!("VictoriaMetrics")),
        Box::new(|v| panel_mut(v, MSGS)["datasource"] = json!({"uid": "-- Mixed --"})),
        Box::new(|v| {
            panel_mut(v, MSGS)
                .as_object_mut()
                .unwrap()
                .remove("datasource");
        }),
        Box::new(|v| {
            panel_mut(v, MSGS)["targets"][0]
                .as_object_mut()
                .unwrap()
                .remove("datasource");
        }),
        // A target on the other datasource than its panel.
        Box::new(|v| panel_mut(v, MSGS)["targets"][0]["datasource"]["uid"] = json!("vl")),
        // A target without a query, a panel without a target or a title.
        Box::new(|v| panel_mut(v, MSGS)["targets"][0]["expr"] = json!("")),
        Box::new(|v| {
            panel_mut(v, MSGS)["targets"][0]
                .as_object_mut()
                .unwrap()
                .remove("expr");
        }),
        Box::new(|v| panel_mut(v, MSGS)["targets"] = json!([])),
        Box::new(|v| panel_mut(v, QUEUE)["title"] = json!("")),
        // A variable on another datasource or of another kind.
        Box::new(|v| var_mut(v, "venue")["datasource"]["uid"] = json!("x")),
        Box::new(|v| var_mut(v, "venue")["type"] = json!("custom")),
        // A panel nested in a row is checked as well.
        Box::new(|v| {
            let panels = v["panels"].as_array_mut().unwrap();
            let i = panels.iter().position(|p| p["title"] == QUEUE).unwrap();
            let mut child = panels.remove(i);
            child["datasource"]["uid"] = json!("x");
            panels.push(json!({
                "type": "row", "title": "행", "collapsed": true, "panels": [child]
            }));
        }),
    ];
    for f in cases {
        plant_json(D2, f, &["G6"]);
    }
    // The text panel holds no query.
    plant_json(
        D3,
        |v| panel_mut(v, TEXT_TITLE)["datasource"] = json!({"type": "prometheus", "uid": "vm"}),
        &["G6"],
    );
    plant_json(
        D3,
        |v| panel_mut(v, TEXT_TITLE)["targets"] = json!([{"refId": "A", "expr": "up"}]),
        &["G6"],
    );
    // A row holds no query either.
    plant_json(
        D2,
        |v| {
            v["panels"].as_array_mut().unwrap().push(json!({
                "type": "row", "title": "행", "collapsed": false, "panels": [],
                "targets": [{"refId": "A", "expr": "up"}]
            }))
        },
        &["G6"],
    );
    // Two dashboards with one uid: Grafana loads one of them.
    plant_json(D2, |v| v["uid"] = json!("d3-system"), &["G6", "G8"]);
    // A third dashboard, installed, without a uid: Grafana would invent one.
    let mut t = Tree::real();
    let mut d4: Value = serde_json::from_str(&t.files[D2]).unwrap();
    d4.as_object_mut().unwrap().remove("uid");
    d4["title"] = json!("D4");
    t.set(
        "deploy/observability/grafana/dashboards/d4.json",
        &serde_json::to_string_pretty(&d4).unwrap(),
    );
    let install = "deploy/observability/install.toml";
    let entries = format!(
        "{}\n[[file]]\nsrc = \"grafana/dashboards/d4.json\"\ndst = \"/etc/hl-oms-obs/grafana/dashboards/d4.json\"\nmode = \"0644\"\n",
        t.files[install]
    );
    t.set(install, &entries);
    assert_rules(&crate::check(&t), &["G6"]);
}

#[test]
fn the_system_dashboard_has_the_failed_jobs_text_panel() {
    let text = |v: &mut Value| panel_mut(v, TEXT_TITLE).clone();
    let cases: Vec<Edit> = vec![
        Box::new(|v| {
            v["panels"]
                .as_array_mut()
                .unwrap()
                .retain(|p| p["type"] != "text");
        }),
        Box::new(move |v| {
            let mut t = text(v);
            t["id"] = json!(99);
            v["panels"].as_array_mut().unwrap().push(t);
        }),
        Box::new(|v| {
            let c = panel_mut(v, TEXT_TITLE)["options"]["content"]
                .as_str()
                .unwrap()
                .replace(
                    "systemctl list-units --failed 'md-*' 'crypto-lake-audit*'",
                    "systemctl list-units --failed",
                );
            panel_mut(v, TEXT_TITLE)["options"]["content"] = json!(c);
        }),
        // `systemctl --failed <pattern>` reads the pattern as a verb and
        // stops with "Unknown command verb" (systemd 259): only
        // `list-units --failed` takes patterns.
        Box::new(|v| {
            let c = panel_mut(v, TEXT_TITLE)["options"]["content"]
                .as_str()
                .unwrap()
                .replace("systemctl list-units --failed", "systemctl --failed");
            panel_mut(v, TEXT_TITLE)["options"]["content"] = json!(c);
        }),
        Box::new(|v| panel_mut(v, TEXT_TITLE)["title"] = json!("일일 작업")),
        // The alert a failed job sends is named.
        Box::new(|v| {
            let c = panel_mut(v, TEXT_TITLE)["options"]["content"]
                .as_str()
                .unwrap()
                .replace("[MON P2] DailyJobFailed", "DailyJobFailed");
            panel_mut(v, TEXT_TITLE)["options"]["content"] = json!(c);
        }),
    ];
    for f in cases {
        plant_json(D3, f, &["G6"]);
    }
    // Another dashboard may have text panels.
    let mut t = Tree::real();
    let mut panel = serde_json::Value::Null;
    edit(&mut t, D3, |v| panel = panel_mut(v, TEXT_TITLE).clone());
    edit(&mut t, D2, |v| {
        v["panels"].as_array_mut().unwrap().push(panel)
    });
    assert_rules(&crate::check(&t), &[]);
}

#[test]
fn the_daily_check_names_the_export() {
    // An export exit 1 (a lake write or schema error while the OMS is up)
    // has no metric and no alert: the daily command is its only signal.
    assert!(FAILED_JOBS_COMMAND.contains(" 'oms-export*'"));
    plant_json(
        D3,
        |v| {
            let c = panel_mut(v, TEXT_TITLE)["options"]["content"]
                .as_str()
                .unwrap()
                .replace(" 'oms-export*'", "");
            panel_mut(v, TEXT_TITLE)["options"]["content"] = json!(c);
        },
        &["G6"],
    );
}

#[test]
fn a_dashboard_with_an_unknown_metric_fails() {
    let set = |title: &'static str, e: &'static str| -> Edit {
        Box::new(move |v| panel_mut(v, title)["targets"][0]["expr"] = json!(e))
    };
    let query = |name: &'static str, q: &'static str| -> Edit {
        Box::new(move |v| var_mut(v, name)["query"]["query"] = json!(q))
    };
    let cases: Vec<Edit> = vec![
        // A name in no part of the catalogue, after `or`, inside a function.
        set(
            MSGS,
            "sum by (market) (sum_over_time(md_msgz{venue=~\"$venue\"}[1m])) / 60",
        ),
        set(
            QUEUE,
            "max by (conn) (md_queue_bytes) or max(lake_audit_runs_total)",
        ),
        // A label no entry has, a function not allowed, a shape the
        // scanner does not read.
        set(QUEUE, "max by (conn) (md_queue_bytes{venu=~\"$venue\"})"),
        set(QUEUE, "histogram_quantile(0.99, md_queue_bytes)"),
        set(QUEUE, "md_queue_bytes by (conn)"),
        // Templating: an unknown metric, a label the metric lacks, the
        // one-argument form, another query function, the string form.
        query("venue", "label_values(md_heartbeat_ts, venue)"),
        query("venue", "label_values(md_collector_heartbeat_ts, market)"),
        query("venue", "label_values(venue)"),
        query("venue", "query_result(up)"),
        Box::new(|v| var_mut(v, "venue")["query"] = json!("label_values(nosuch, venue)")),
    ];
    for f in cases {
        plant_json(D2, f, &["G7"]);
    }
    plant_json(
        D5,
        query(
            "symbol",
            "label_values(md_spread_bp{venu=~\"$venue\"}, symbol)",
        ),
        &["G7"],
    );
    // vmalert's ALERTS left out of the catalogue: the open-alert panels
    // read a name nobody writes (and a label no entry has).
    let mut t = Tree::real();
    t.replace(
        "deploy/observability/metrics.toml",
        "[[stack]]\nname = \"ALERTS\"\nlabels = [\"alertname\", \"alertstate\", \"severity\", \"venue\", \"alertgroup\"]\ncomponent = \"vmalert\"\nversion = \"v1.157.0\"\n",
        "",
    );
    let f = crate::check(&t);
    assert_rules(&f, &["G7"]);
    assert!(
        f.iter()
            .any(|x| x.text.contains("ALERTS is in no part of the metric catalogue")),
        "{f:?}"
    );
    // A VictoriaLogs panel's LogsQL is not read as MetricsQL.
    let mut t = Tree::real();
    edit(&mut t, D2, |v| {
        let p = panel_mut(v, QUEUE);
        p["datasource"] = json!({"type": "victoriametrics-logs-datasource", "uid": "vl"});
        p["targets"] = json!([{
            "refId": "A",
            "datasource": {"type": "victoriametrics-logs-datasource", "uid": "vl"},
            "expr": "_time:5m service:=\"md-collector\" level:=error | stats by (venue) count() errors"
        }]);
    });
    assert_rules(&crate::check(&t), &[]);
}

#[test]
fn the_market_data_and_system_dashboards_exist() {
    let mut t = Tree::real();
    t.remove(D2);
    assert_rules(&crate::check(&t), &["U14", "G8"]);
    plant_json(D3, |v| v["uid"] = json!("d3"), &["G8"]);
    plant_json(D2, |v| v["title"] = json!("D2 시세"), &["G8"]);
    // The audit panel shows the alert's own value, not `increase`.
    plant_json(
        D3,
        |v| {
            panel_mut(v, AUDIT_PANEL)["targets"][0]["expr"] =
                json!("max by (venue) (increase(lake_audit_fail_total[26h]))")
        },
        &["G8"],
    );
    // The stale-topic panel shows `MdTopicsStale`'s value: not every
    // channel (quiet trade channels are always stale), not summed over
    // markets (one market's stale book hides under the other's).
    let stale = |e: &'static str| -> Edit {
        Box::new(move |v| panel_mut(v, STALE_PANEL)["targets"][0]["expr"] = json!(e))
    };
    for f in [
        stale(
            "count by (channel) (md_last_msg_age_s{venue=~\"$venue\"} > 60) / count by (channel) (md_last_msg_age_s{venue=~\"$venue\"})",
        ),
        stale(
            "count by (channel) (md_last_msg_age_s{venue=~\"$venue\", channel=~\"orderbook.*\"} > 60) / count by (channel) (md_last_msg_age_s{venue=~\"$venue\", channel=~\"orderbook.*\"})",
        ),
        stale(
            "count by (venue, market, channel) (md_last_msg_age_s{venue=~\"$venue\", channel=~\"orderbook.*\"} > 30) / count by (venue, market, channel) (md_last_msg_age_s{venue=~\"$venue\", channel=~\"orderbook.*\"})",
        ),
        // The zero fill only with the ratio's own denominator: a constant 0
        // would also show 0 while the collector sends nothing.
        stale(
            "count by (venue, market, channel) (md_last_msg_age_s{venue=~\"$venue\", channel=~\"orderbook.*\"} > 60) / count by (venue, market, channel) (md_last_msg_age_s{venue=~\"$venue\", channel=~\"orderbook.*\"}) or vector(0)",
        ),
        stale(
            "count by (venue, market, channel) (md_last_msg_age_s{venue=~\"$venue\", channel=~\"orderbook.*\"} > 60) / count by (venue, market, channel) (md_last_msg_age_s{venue=~\"$venue\", channel=~\"orderbook.*\"}) or 0 * count by (venue, market, channel) (md_last_msg_age_s{venue=~\"$venue\"})",
        ),
    ] {
        plant_json(D2, f, &["G8"]);
    }
    // `MdTopicsStale` changed without its panel.
    plant(
        "deploy/observability/vmalert/metrics/market-data.rules.json",
        "(md_last_msg_age_s{channel=~\\\"orderbook.*\\\"} > 60)",
        "(md_last_msg_age_s{channel=~\\\"orderbook.*\\\"} > 90)",
        &["G8"],
    );
    // The gap and reconnect panels show their alert's value, the sum over
    // every channel of a market: split by channel, each line is a share of
    // it and stays under the threshold while the alert fires.
    let sum = |panel: &'static str, e: &'static str| -> Edit {
        Box::new(move |v| panel_mut(v, panel)["targets"][0]["expr"] = json!(e))
    };
    for f in [
        sum(
            GAPS_PANEL,
            "sum by (venue, market, channel) (increase(md_gaps_total{venue=~\"$venue\"}[10m]))",
        ),
        sum(
            RECONNECTS_PANEL,
            "sum by (venue, market, channel) (increase(md_reconnects_total{venue=~\"$venue\"}[10m]))",
        ),
        sum(
            RECONNECTS_PANEL,
            "sum by (venue, market) (increase(md_reconnects_total{venue=~\"$venue\"}[5m]))",
        ),
    ] {
        plant_json(D2, f, &["G8"]);
    }
    // `MdReconnectsHigh` and `MdGapsHigh` changed without their panels.
    for (from, to) in [
        (
            "increase(md_reconnects_total[10m])) > 10",
            "increase(md_reconnects_total[15m])) > 10",
        ),
        (
            "sum by (venue, market) (increase(md_gaps_total[10m]))",
            "sum by (venue) (increase(md_gaps_total[10m]))",
        ),
    ] {
        plant(
            "deploy/observability/vmalert/metrics/market-data.rules.json",
            from,
            to,
            &["G8"],
        );
    }
    // The table naming the cause of `MdTopicsStale` ranks only the alert's
    // channels: over every channel, quiet trade channels (always past 60 s)
    // fill the 20 rows and push the stale book out.
    for e in [
        "topk(20, max by (venue, market, symbol, channel) (md_last_msg_age_s{venue=~\"$venue\"}))",
        "topk(20, max by (venue, market, symbol, channel) (md_last_msg_age_s{venue=~\"$venue\", channel=~\"publicTrade\"}))",
    ] {
        plant_json(D2, move |v| panel_mut(v, STALEST)["targets"][0]["expr"] = json!(e), &["G8"]);
    }
    // `MdTopicsStale`'s channels changed without the table (and the ratio
    // panel).
    plant(
        "deploy/observability/vmalert/metrics/market-data.rules.json",
        "(md_last_msg_age_s{channel=~\\\"orderbook.*\\\"} > 60) / count by (venue, market, channel) (md_last_msg_age_s{channel=~\\\"orderbook.*\\\"})",
        "(md_last_msg_age_s{channel=~\\\"orderbook.50\\\"} > 60) / count by (venue, market, channel) (md_last_msg_age_s{channel=~\\\"orderbook.50\\\"})",
        &["G8"],
    );
    // An alert changed without its panel (R7 pins the alert).
    let lake ="deploy/observability/vmalert/metrics/lake.rules.json";
    plant(
        lake,
        "last_over_time(lake_audit_fail_total[26h]) * 0)) > 0",
        "last_over_time(lake_audit_fail_total[25h]) * 0)) > 0",
        &["R7", "G8"],
    );
    // The memory panel's caps are the units' MemoryMax (rule U6).
    let mem = |from: &'static str, to: &'static str| -> Edit {
        Box::new(move |v| {
            let e = panel_mut(v, MEMORY_PANEL)["targets"][0]["expr"]
                .as_str()
                .unwrap()
                .to_string();
            assert_eq!(e.matches(from).count(), 1, "{from}");
            panel_mut(v, MEMORY_PANEL)["targets"][0]["expr"] = json!(e.replacen(from, to, 1));
        })
    };
    for f in [
        mem(
            "{job=\"alertmanager\"} / 104857600",
            "{job=\"alertmanager\"} / 1048576000",
        ),
        mem(
            " or process_resident_memory_bytes{job=\"alertmanager\"} / 104857600",
            "",
        ),
        mem(
            "{job=\"alertmanager\"} / 104857600",
            "{job=\"alertmanager\"} / 104857600 or process_resident_memory_bytes{job=\"grafana\"} / 536870912",
        ),
    ] {
        plant_json(D3, f, &["G8"]);
    }
    // The collector's memory over its own cgroup limit (ADR-047), the
    // alert's term without `0.9 *`: gone, over a fixed cap, or the peak.
    for e in [
        None,
        Some("md_collector_memory_bytes / 1073741824"),
        Some("md_collector_memory_peak_bytes / md_collector_memory_max_bytes"),
    ] {
        plant_json(
            D3,
            move |v| {
                let t = panel_mut(v, MEMORY_PANEL)["targets"].as_array_mut().unwrap();
                assert_eq!(t.len(), 2);
                match e {
                    None => {
                        t.pop();
                    }
                    Some(e) => t[1]["expr"] = json!(e),
                }
            },
            &["G8"],
        );
    }
}

const D1: &str = "deploy/observability/grafana/dashboards/d1-trading.json";
const D4: &str = "deploy/observability/grafana/dashboards/d4-events.json";

#[test]
fn the_trading_and_event_dashboards_exist() {
    for (path, rules) in [(D1, &["U14", "G8"][..]), (D4, &["U14", "G8"][..])] {
        let mut t = Tree::real();
        t.remove(path);
        assert_rules(&crate::check(&t), rules);
    }
    plant_json(D1, |v| v["uid"] = json!("d1"), &["G8"]);
    plant_json(D4, |v| v["title"] = json!("D4 사건"), &["G8"]);
    // The open alerts are vmalert's ALERTS (G4 allows vm and vl only).
    let t = Tree::real();
    let d1: Value = serde_json::from_str(&t.files[D1]).unwrap();
    let alerts = d1["panels"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["title"] == "열린 알림")
        .unwrap();
    assert_eq!(alerts["targets"][0]["expr"], "ALERTS{alertstate=\"firing\"}");
    assert_eq!(alerts["datasource"]["uid"], "vm");
}

#[test]
fn the_trading_dashboard_shows_limits_and_distances() {
    let limits = |f: fn(&mut Value)| -> Edit {
        Box::new(move |v| f(panel_mut(v, LIMITS_TITLE)))
    };
    let cases: Vec<Edit> = vec![
        // A target dropped: the limits without the distance, or the reverse.
        limits(|p| {
            p["targets"].as_array_mut().unwrap().pop();
        }),
        limits(|p| {
            p["targets"].as_array_mut().unwrap().remove(0);
        }),
        // Another series, a filter that hides a kind, a third target.
        limits(|p| p["targets"][1]["expr"] = json!("oms_limit_distance{venue=~\"$venue\", kind=\"daily_loss\"}")),
        limits(|p| p["targets"][0]["expr"] = json!("oms_position_qty{venue=~\"$venue\"}")),
        limits(|p| {
            let t = p["targets"][0].clone();
            p["targets"].as_array_mut().unwrap().push(t);
        }),
        // Not a table, or the panel gone.
        limits(|p| p["type"] = json!("timeseries")),
        limits(|p| p["title"] = json!("한도")),
        // The rows not joined: merge alone keys on `__name__`, which differs
        // between the two targets, so a limit and its distance stay on two
        // rows; no merge at all; the name kept.
        limits(|p| p["transformations"] = json!([{"id": "merge", "options": {}}])),
        limits(|p| p["transformations"] = json!([])),
        limits(|p| {
            p.as_object_mut().unwrap().remove("transformations");
        }),
        limits(|p| p["transformations"][0]["options"]["exclude"]["names"] = json!(["Time"])),
    ];
    for f in cases {
        plant_json(D1, f, &["G8"]);
    }
    // A name the projector does not push is G7 as anywhere else.
    plant_json(
        D1,
        |v| panel_mut(v, "포지션")["targets"][0]["expr"] = json!("oms_position_value{venue=~\"$venue\"}"),
        &["G7"],
    );
}

#[test]
fn the_event_dashboard_names_only_journal_event_kinds() {
    let order = |f: fn(&mut Value)| -> Edit { Box::new(move |v| f(panel_mut(v, EVENT_PANELS[0]))) };
    let expr = |p: &mut Value, from: &str, to: &str| {
        let e = p["targets"][0]["expr"].as_str().unwrap().to_string();
        assert_eq!(e.matches(from).count(), 1, "{from}");
        p["targets"][0]["expr"] = json!(e.replacen(from, to, 1));
    };
    // A misspelt kind: order_accepted is in no list, order_acepted is no
    // event kind.
    let mut t = Tree::real();
    edit(&mut t, D4, |v| {
        expr(panel_mut(v, EVENT_PANELS[0]), "kind:in(order_accepted,", "kind:in(order_acepted,")
    });
    let f = crate::check(&t);
    assert_rules(&f, &["G10"]);
    assert_eq!(f.len(), 2, "{f:?}");
    // A kind in both panels.
    let mut t = Tree::real();
    edit(&mut t, D4, |v| {
        expr(panel_mut(v, EVENT_PANELS[1]), "kind:in(config_activated,", "kind:in(fill_parked, config_activated,")
    });
    let f = crate::check(&t);
    assert_rules(&f, &["G10"]);
    assert!(f.len() == 1 && f[0].text.contains("fill_parked is in 2"), "{f:?}");
    // A new event kind with no place.
    let mut t = Tree::real();
    t.replace(
        EVENT_RS,
        "            Event::MonitorChanged { .. } => \"monitor_changed\",\n",
        "            Event::MonitorChanged { .. } => \"monitor_changed\",\n            Event::MarginCalled { .. } => \"margin_called\",\n",
    );
    let f = crate::check(&t);
    assert_rules(&f, &["G10"]);
    assert!(f.len() == 1 && f[0].text.contains("margin_called is in 0"), "{f:?}");
    // The names of `impl Input` are not event kinds; nor is Event::name
    // found under another name.
    let mut t = Tree::real();
    t.replace(EVENT_RS, "impl Event {", "impl Evnt {");
    assert_rules(&crate::check(&t), &["G10"]);
    let events = event_names(&Tree::real().files[EVENT_RS]).unwrap();
    assert_eq!(events.len(), 51);
    assert!(!events.iter().any(|e| e == "boot"));
    let mut d4: Value = serde_json::from_str(&Tree::real().files[D4]).unwrap();
    let panel_lists: Vec<Vec<String>> = EVENT_PANELS
        .iter()
        .map(|title| {
            let e = panel_mut(&mut d4, title)["targets"][0]["expr"].as_str().unwrap().to_string();
            kind_list(&e).unwrap()
        })
        .collect();
    assert_eq!(panel_lists.iter().map(Vec::len).collect::<Vec<_>>(), [19, 23]);
    let lists = |left: &[&str]| -> Vec<Vec<String>> {
        let mut l = panel_lists.clone();
        l.push(left.iter().map(|s| s.to_string()).collect());
        l
    };
    assert!(kind_partition(&events, &lists(LEFT_OUT)).is_empty());
    let mut boot = LEFT_OUT.to_vec();
    boot.push("boot");
    let f = kind_partition(&events, &lists(&boot));
    assert!(f.len() == 1 && f[0].starts_with("boot is no event kind"), "{f:?}");
    let f = kind_partition(&events, &lists(&LEFT_OUT[1..]));
    assert!(f.len() == 1 && f[0].starts_with("watcher_heartbeat is in 0"), "{f:?}");
    // The frame of a query: another stream, no venue filter, fewer fields,
    // a smaller limit, the panel on VictoriaMetrics.
    for (from, to) in [
        ("_stream:{service=\"oms\"}", "_stream:{service=\"oms-projector\"}"),
        (" venue:=\"$venue\"", ""),
        (" order_id, wire_id,", " order_id,"),
        ("limit 1000", "limit 10"),
    ] {
        let mut t = Tree::real();
        edit(&mut t, D4, |v| expr(panel_mut(v, EVENT_PANELS[1]), from, to));
        assert_rules(&crate::check(&t), &["G8"]);
    }
    plant_json(D4, order(|p| p["title"] = json!("주문")), &["G8"]);
    // On VictoriaMetrics the LogsQL is also read as MetricsQL (G7).
    plant_json(
        D4,
        order(|p| {
            p["datasource"] = json!({"type": "prometheus", "uid": "vm"});
            p["targets"][0]["datasource"] = json!({"type": "prometheus", "uid": "vm"});
        }),
        &["G7", "G8"],
    );
}

const D5: &str = "deploy/observability/grafana/dashboards/d5-market-data.json";
const STALEST: &str = "호가가 가장 오래 안 들어온 종목 20개";
const LAG_TOP: &str = "가장 늦게 도착하는 종목 20개";
const SPREAD_TOP: &str = "매수·매도 가격 차이가 큰 종목 20개";
const THIN_QUOTE: &str = "주문이 얇은 종목 20개 (USDT 환산)";
const SPREAD: &str = "고른 종목의 매수·매도 가격 차이";
const DEPTH_10: &str = "고른 종목 주문 쌓인 양: 가까운 10개 가격대";

#[test]
fn the_collection_dashboard_does_not_grow_with_the_symbols() {
    let set = |title: &'static str, e: &'static str| -> Edit {
        Box::new(move |v| panel_mut(v, title)["targets"][0]["expr"] = json!(e))
    };
    let cases: Vec<Edit> = vec![
        // The symbol variable put back into D2.
        Box::new(|v| {
            v["templating"]["list"].as_array_mut().unwrap().push(json!({
                "name": "symbol", "label": "종목", "type": "query",
                "datasource": {"type": "prometheus", "uid": "vm"},
                "query": {"query": "label_values(md_spread_bp{venue=~\"$venue\"}, symbol)", "refId": "s"},
                "multi": true, "includeAll": true
            }))
        }),
        // Under another name, the same list of symbols.
        Box::new(|v| {
            v["templating"]["list"].as_array_mut().unwrap().push(json!({
                "name": "sym", "label": "종목", "type": "query",
                "datasource": {"type": "prometheus", "uid": "vm"},
                "query": {"query": "label_values(md_spread_bp{venue=~\"$venue\"}, symbol)", "refId": "s"},
                "multi": true, "includeAll": true
            }))
        }),
        // A per-symbol panel put back into D2: one line per symbol.
        Box::new(|v| {
            let mut p = panel_mut(v, QUEUE).clone();
            p["id"] = json!(99);
            p["title"] = json!("스프레드 (bp, 종목별)");
            p["targets"][0]["expr"] = json!("md_spread_bp{venue=~\"$venue\"}");
            v["panels"].as_array_mut().unwrap().push(p);
        }),
        // An aggregation that keeps the symbol, or none at all.
        set(
            MSGS,
            "max by (venue, market, symbol) (md_recv_lag_ms{venue=~\"$venue\", quantile=\"0.99\"})",
        ),
        set(QUEUE, "md_queue_bytes{venue=~\"$venue\"} or md_gaps_total{venue=~\"$venue\"}"),
        // A worst-symbol table that is not bounded: more than 20 rows, a
        // second selector beside the topk, a time series (topk per step),
        // a range query.
        set(
            LAG_TOP,
            "topk(50, max by (venue, market, symbol, channel) (md_recv_lag_ms{venue=~\"$venue\", quantile=\"0.99\"}))",
        ),
        set(
            LAG_TOP,
            "topk(20, md_recv_lag_ms{venue=~\"$venue\", quantile=\"0.99\"}) or md_recv_lag_ms{venue=~\"$venue\", quantile=\"0.5\"}",
        ),
        Box::new(|v| panel_mut(v, STALEST)["type"] = json!("timeseries")),
        Box::new(|v| panel_mut(v, LAG_TOP)["targets"][0]["instant"] = json!(false)),
        // Instant and range both: Grafana runs both queries.
        Box::new(|v| panel_mut(v, LAG_TOP)["targets"][0]["range"] = json!(true)),
    ];
    for f in cases {
        plant_json(D2, f, &["G11"]);
    }
    // An aggregation without the symbol in either form passes.
    for e in [
        "sum(md_queue_bytes{venue=~\"$venue\"}) by (venue, conn)",
        "sum without (symbol) (md_gaps_total{venue=~\"$venue\"})",
    ] {
        let mut t = Tree::real();
        edit(&mut t, D2, |v| panel_mut(v, QUEUE)["targets"][0]["expr"] = json!(e));
        assert_rules(&crate::check(&t), &[]);
    }
}

#[test]
fn the_market_data_dashboard_draws_only_chosen_symbols() {
    let cases: Vec<Edit> = vec![
        // "All" would draw every symbol in every time series.
        Box::new(|v| var_mut(v, "symbol")["includeAll"] = json!(true)),
        Box::new(|v| {
            var_mut(v, "symbol")
                .as_object_mut()
                .unwrap()
                .remove("includeAll");
        }),
        Box::new(|v| {
            v["templating"]["list"]
                .as_array_mut()
                .unwrap()
                .retain(|x| x["name"] != "symbol");
        }),
        // A time series without the symbol filter, or with another one.
        Box::new(|v| {
            panel_mut(v, SPREAD)["targets"][0]["expr"] =
                json!("md_spread_bp{venue=~\"$venue\", market=~\"$market\"}")
        }),
        Box::new(|v| {
            panel_mut(v, DEPTH_10)["targets"][1]["expr"] = json!(
                "md_depth_qty{venue=~\"$venue\", market=~\"$market\", symbol=~\".*\", levels=\"10\", side=\"ask\"}"
            )
        }),
        // A table over all symbols that is not bounded.
        Box::new(|v| panel_mut(v, SPREAD_TOP)["targets"][0]["instant"] = json!(false)),
        Box::new(|v| panel_mut(v, SPREAD_TOP)["targets"][0]["range"] = json!(true)),
        Box::new(|v| panel_mut(v, THIN_QUOTE)["type"] = json!("timeseries")),
    ];
    for f in cases {
        plant_json(D5, f, &["G11"]);
    }
}

#[test]
fn the_market_data_dashboard_exists() {
    let mut t = Tree::real();
    t.remove(D5);
    assert_rules(&crate::check(&t), &["U14", "G8"]);
    plant_json(D5, |v| v["uid"] = json!("d5"), &["G8"]);
    plant_json(D5, |v| v["title"] = json!("D5 시세"), &["G8"]);
    // G6 and G7 read D5 as every dashboard.
    plant_json(D5, |v| panel_mut(v, SPREAD)["datasource"]["uid"] = json!("x"), &["G6"]);
    plant_json(
        D5,
        |v| panel_mut(v, SPREAD)["targets"][0]["expr"] = json!("md_spread{venue=~\"$venue\", symbol=~\"$symbol\"}"),
        &["G7"],
    );
    plant_json(
        D5,
        |v| var_mut(v, "market")["query"]["query"] = json!("label_values(md_spread_bp{venue=~\"$venue\"}, side)"),
        &["G7"],
    );
}

const D6: &str = "deploy/observability/grafana/dashboards/d6-pipeline.json";
const NOT_AUDITED: &str = "아직 검증 안 된 파일 수";
const JOBS_TABLE: &str = "일일 작업마다 마지막 결과";

#[test]
fn the_pipeline_dashboard_leaves_the_macro_job_to_its_own_board() {
    // D6 answers for the four jobs of the coin lake; `macro` is on D8.
    let mut t = Tree::real();
    let mut selectors = Vec::new();
    edit(&mut t, D6, |v| {
        let text = v.to_string();
        for (at, _) in text.match_indices("daily_job_") {
            let name_end = text[at..]
                .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                .unwrap();
            if let Some(labels) = text[at + name_end..].strip_prefix('{') {
                selectors.push(labels[..labels.find('}').unwrap()].replace('\\', ""));
            }
        }
    });
    assert!(!selectors.is_empty());
    for labels in selectors {
        assert!(labels.contains("job!=\"macro\""), "{labels}");
    }
}

#[test]
fn the_pipeline_dashboard_exists_and_follows_the_not_audited_alert() {
    let mut t = Tree::real();
    t.remove(D6);
    assert_rules(&crate::check(&t), &["U14", "G8"]);
    plant_json(D6, |v| v["uid"] = json!("d6"), &["G8"]);
    plant_json(D6, |v| v["title"] = json!("D6 파이프라인"), &["G8"]);
    // The not-audited panel shows `LakeNotAudited`'s value with the venue
    // filter: not the raw gauge (it drops out between audits), not another
    // window.
    for e in [
        "max by (venue) (lake_audit_not_audited_files{venue=~\"$venue\"})",
        "max by (venue) (last_over_time(lake_audit_not_audited_files{venue=~\"$venue\"}[1d]))",
        "max by (venue) (last_over_time(lake_audit_not_audited_files[3d]))",
    ] {
        plant_json(
            D6,
            move |v| panel_mut(v, NOT_AUDITED)["targets"][0]["expr"] = json!(e),
            &["G8"],
        );
    }
    // `LakeNotAudited` changed without its panel.
    plant(
        "deploy/observability/vmalert/metrics/lake.rules.json",
        "last_over_time(lake_audit_not_audited_files[3d])) > 0",
        "last_over_time(lake_audit_not_audited_files[2d])) > 0",
        &["G8"],
    );
    // G6 and G7 read D6 as every dashboard: the job metrics are catalogued.
    plant_json(
        D6,
        |v| panel_mut(v, JOBS_TABLE)["datasource"]["uid"] = json!("x"),
        &["G6"],
    );
    plant_json(
        D6,
        |v| {
            panel_mut(v, JOBS_TABLE)["targets"][0]["expr"] =
                json!("max by (job, venue) (last_over_time(daily_job_ok{venue=~\"$venue|\"}[30d]))")
        },
        &["G7"],
    );
}

const GOAL: &str = "어제 데이터 완료";
const BUILT_THROUGH: &str = "L1이 만들어진 마지막 날짜";
const PX_TABLE: &str = "하루 가격 폭이 큰 종목 20개 (최근 날짜)";

#[test]
fn the_pipeline_goal_reads_what_the_daily_alert_reads() {
    // The goal and the built-through date read `LakeDailyIncomplete`'s
    // series and window: not another window, not the raw gauge.
    for (title, from, to) in [
        (GOAL, "[3d])) < bool 86400", "[1d])) < bool 86400"),
        (GOAL, "time() - max by", "time() - min by"),
        (
            BUILT_THROUGH,
            "last_over_time(lake_l1_built_through_ts{venue=~\"$venue\"}[3d])",
            "lake_l1_built_through_ts{venue=~\"$venue\"}",
        ),
    ] {
        plant_json(
            D6,
            move |v| {
                let t = &mut panel_mut(v, title)["targets"][0]["expr"];
                let e = t.as_str().unwrap().replacen(from, to, 1);
                *t = json!(e);
            },
            &["G8"],
        );
    }
    // The panel gone.
    plant_json(
        D6,
        |v| {
            v["panels"]
                .as_array_mut()
                .unwrap()
                .retain(|p| p["title"] != GOAL);
        },
        &["G8"],
    );
}

#[test]
fn the_pipeline_content_rows_do_not_grow_with_the_symbols() {
    // A per-symbol series drawn over time, a table over every symbol, a
    // bigger table, a range query (G11, ADR-044, ADR-046).
    for e in [
        "lake_l1_trade_px_range_bp{venue=~\"$venue\"}",
        "max by (venue, market, symbol) (last_over_time(lake_l1_trade_px_range_bp{venue=~\"$venue\"}[2d]))",
        "topk(50, max by (venue, market, symbol) (last_over_time(lake_l1_trade_px_range_bp{venue=~\"$venue\"}[2d])))",
    ] {
        plant_json(
            D6,
            move |v| panel_mut(v, PX_TABLE)["targets"][0]["expr"] = json!(e),
            &["G11"],
        );
    }
    plant_json(
        D6,
        |v| panel_mut(v, PX_TABLE)["targets"][1]["range"] = json!(true),
        &["G11"],
    );
    // A variable over the symbols.
    plant_json(
        D6,
        |v| {
            v["templating"]["list"].as_array_mut().unwrap().push(json!({
                "name": "symbol", "label": "종목", "type": "query",
                "datasource": {"type": "prometheus", "uid": "vm"},
                "query": {"query": "label_values(lake_l1_trades{venue=~\"$venue\"}, symbol)", "refId": "s"},
                "definition": "label_values(lake_l1_trades{venue=~\"$venue\"}, symbol)",
                "refresh": 2, "multi": true, "includeAll": true
            }))
        },
        &["G11"],
    );
    // Aggregated over the symbols: no finding.
    plant_json(
        D6,
        |v| {
            panel_mut(v, PX_TABLE)["targets"][0]["expr"] = json!(
                "max by (venue, market) (last_over_time(lake_l1_trade_px_range_bp{venue=~\"$venue\"}[2d]))"
            )
        },
        &[],
    );
}
