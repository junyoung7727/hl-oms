//! What `xtask docs` generates from the lake's task table (`lake-dag`): the
//! status rules, two panels of the crypto dashboard, a document and its picture. `xtask dag`
//! writes the two files that are installed; CI fails when those differ from the committed ones.

use std::fmt::Write as _;

use lake_dag::{Job, SLOW_FACTOR, SLOW_MIN_S, State, Task, Unit, VALUE_FACTOR};
use serde_json::{Value, json};

pub const RULES: &str = "deploy/observability/vmalert/metrics/lake-dag.rules.json";
pub const BOARD: &str = "deploy/observability/grafana/dashboards/crypto.json";
/// The board as committed: `board` replaces its panels 1 and 2 and keeps the rest.
const COMMITTED: &str =
    include_str!("../../../deploy/observability/grafana/dashboards/crypto.json");
pub const DOC: &str = "docs/generated/lake-dag.md";
pub const PICTURE: &str = "docs/generated/lake-dag.svg";

/// Seconds since the collector's last heartbeat: WARN, and FAIL as the
/// alert `MdCollectorDown`.
const STREAM_WARN_S: u32 = 30;
const STREAM_FAIL_S: u32 = 60;
/// The handler of a job's end reads systemd's times: a result this many
/// seconds before the run's start still belongs to it.
const START_SLACK_S: u32 = 5;
/// How far back the last result is looked for.
const BACK: &str = "30d";

/// The files that are installed: path and text.
fn deployed() -> Vec<(&'static str, String)> {
    let text = |v: &Value| format!("{}\n", serde_json::to_string_pretty(v).unwrap_or_default());
    vec![(RULES, text(&rules())), (BOARD, text(&board()))]
}

/// `xtask dag`: writes the installed files only, no document.
pub fn run(root: &std::path::Path) -> i32 {
    for (path, text) in deployed() {
        if let Err(e) = std::fs::write(root.join(path), text) {
            eprintln!("{path}: {e}");
            return 1;
        }
    }
    0
}

/// Every generated file: path and text.
pub fn files() -> Vec<(&'static str, String)> {
    let mut all = deployed();
    all.extend([
        (DOC, doc()),
        // One element a line, so that a change reads as a change.
        (
            PICTURE,
            format!("{}\n", picture(false).replace("><", ">\n<")),
        ),
    ]);
    all
}

// Rules.

fn last(metric: &str, selector: &str) -> String {
    format!("max by (venue) (last_over_time({metric}{{{selector}}}[{BACK}]))")
}

fn newest(metric: &str) -> String {
    format!("max by (venue) (last_over_time({metric}[{BACK}]))")
}

/// 0 OK, 1 SKIPPED, 2 WARN, 3 FAIL (`State`), per venue.
fn task_status(t: Task) -> String {
    let Some(unit) = t.job().unit() else {
        return collector_status(t);
    };
    let sel = format!("task=\"{}\"", t.id());
    let of_job = format!("job=\"{unit}\"");
    let state = last("lake_task_state", &sel);
    let end = last("lake_task_end_ts", &sel);
    let none = format!("{state} * 0");
    // The job failed and its last run left no result of this task (killed,
    // or stopped before it): not this task's failure.
    let start = format!(
        "{} - ({} or {none}) - {START_SLACK_S}",
        last("daily_job_last_end_ts", &of_job),
        last("daily_job_duration_seconds", &of_job)
    );
    let mut cut = format!(
        "({} == bool 0) * ({end} < bool {start})",
        last("daily_job_last_ok", &of_job)
    );
    if t.may_idle() {
        // Unless that run said that this task had no work.
        let idle = last("lake_task_idle_ts", &sel);
        let _ = write!(cut, " * ({idle} < bool {start} or {none} + 1)");
    }
    let cut = format!("({cut} or {none})");
    let stale = format!("(time() - {end} > bool {})", t.max_age_h() * 3600);
    let median = |m: &str| format!("max by (venue) (quantile_over_time(0.5, {m}{{{sel}}}[7d]))");
    let (secs, value) = (
        last("lake_task_seconds", &sel),
        last("lake_task_value", &sel),
    );
    let mut odd = format!(
        "({secs} > bool {} * {SLOW_FACTOR}) * ({secs} > bool {SLOW_MIN_S})",
        median("lake_task_seconds")
    );
    if t.steady_value() {
        let m = median("lake_task_value");
        let _ = write!(
            odd,
            " + ({value} < bool {m} / {VALUE_FACTOR}) + ({value} > bool {m} * {VALUE_FACTOR})"
        );
    }
    let warn = format!("({odd} > bool 0 or {none})");
    format!(
        "{cut} + (1 - {cut}) * ({stale} * 3 + (1 - {stale}) * ({state} + 2 * {warn} * ({state} == bool 0)))"
    )
}

fn collector_status(t: Task) -> String {
    match t {
        // The archiver counts a date's bytes by channel when it builds the
        // date: the reference data must reach the newest built date.
        Task::ReferenceIngest => format!(
            "3 * (max by (venue) (tlast_over_time(lake_l0_date_bytes{{channel=\"instruments\"}}[{BACK}])) < bool {} - 60)",
            newest("lake_l1_built_through_ts")
        ),
        _ => {
            let age = format!("time() - {}", newest("md_collector_heartbeat_ts"));
            format!("2 * ({age} >= bool {STREAM_WARN_S}) + ({age} > bool {STREAM_FAIL_S})")
        }
    }
}

/// A job failed when its last run did, or when it did not run in time.
fn job_status(job: Job, unit: &str) -> String {
    let sel = format!("job=\"{unit}\"");
    format!(
        "3 * (({} == bool 0) + (time() - {} > bool {}) > bool 0)",
        last("daily_job_last_ok", &sel),
        last("daily_job_last_end_ts", &sel),
        job.max_age_h() * 3600
    )
}

fn rules() -> Value {
    let rule = |t: Task| json!({"record": "lake_task_status", "labels": {"task": t.id()}, "expr": task_status(t)});
    let (live, runs): (Vec<Task>, Vec<Task>) = Task::ALL
        .into_iter()
        .partition(|t| *t == Task::StreamIngest);
    let live: Vec<Value> = live.into_iter().map(rule).collect();
    let mut rules: Vec<Value> = runs.into_iter().map(rule).collect();
    rules.extend(Job::ALL.iter().filter_map(|j| {
        let unit = j.unit()?;
        Some(json!({"record": "lake_job_status", "labels": {"job": unit}, "expr": job_status(*j, unit)}))
    }));
    // The stream's limits are seconds, the runs' are hours.
    json!({"groups": [
        {"name": "lake-dag-stream", "interval": "30s", "rules": live},
        {"name": "lake-dag", "interval": "1m", "rules": rules},
    ]})
}

// Drawing. One geometry for the background picture and the live overlays.

const W: i32 = 1960;
const TOP: i32 = 64;
const CARD: (i32, i32) = (194, 92);
const ROW: i32 = 122;
const INK: &str = "#1a1a1a";
const MUTED: &str = "#5f6368";
const BLUE: &str = "#2f5fa8";
const EDGE: &str = "#a0aec0";

fn colour(s: State) -> &'static str {
    match s {
        State::Ok => "#188038",
        State::Skipped => "#9aa0a6",
        State::Warn => "#e37400",
        State::Fail => "#d93025",
    }
}

/// The column of a task: the longest way to it.
fn column(t: Task) -> i32 {
    t.after().iter().map(|a| column(*a) + 1).max().unwrap_or(0)
}

fn in_column(c: i32) -> Vec<Task> {
    Task::ALL.into_iter().filter(|t| column(*t) == c).collect()
}

fn rows() -> i32 {
    let last = Task::ALL.iter().map(|t| column(*t)).max().unwrap_or(0);
    (0..=last)
        .map(|c| in_column(c).len() as i32)
        .max()
        .unwrap_or(1)
}

fn height() -> i32 {
    TOP + 84 + rows() * ROW
}

/// Top left corner of a task's card: columns spread over the width, the
/// tasks of a column around the middle line.
fn at(t: Task) -> (i32, i32) {
    let c = column(t);
    let columns = Task::ALL.iter().map(|t| column(*t)).max().unwrap_or(0) + 1;
    let peers = in_column(c);
    let i = peers.iter().position(|p| *p == t).unwrap_or(0) as i32;
    let step = (W - 52 - CARD.0) / (columns - 1).max(1);
    // An even column leaves the middle line free, like the outer rows.
    let n = peers.len() as i32;
    let spread = if n == 2 { 2 } else { 1 };
    let mid = TOP + 70 + rows() * ROW / 2;
    (
        26 + c * step,
        mid + (2 * i - (n - 1)) * spread * ROW / 2 - CARD.1 / 2,
    )
}

/// The box around the tasks of a job: x, y, width, height.
fn around(job: Job) -> (i32, i32, i32, i32) {
    let of: Vec<(i32, i32)> = Task::ALL
        .into_iter()
        .filter(|t| t.job() == job)
        .map(at)
        .collect();
    let x0 = of.iter().map(|p| p.0).min().unwrap_or(0) - 14;
    let x1 = of.iter().map(|p| p.0).max().unwrap_or(0) + CARD.0 + 14;
    (x0, TOP + 12, x1 - x0, height() - TOP - 24)
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

struct Style {
    size: i32,
    fill: &'static str,
    bold: bool,
    mono: bool,
}

const fn style(size: i32, fill: &'static str, bold: bool, mono: bool) -> Style {
    Style {
        size,
        fill,
        bold,
        mono,
    }
}

fn text(out: &mut String, x: i32, y: i32, s: &Style, t: &str) {
    let bold = if s.bold { " font-weight=\"700\"" } else { "" };
    let mono = if s.mono {
        " font-family=\"'DejaVu Sans Mono','Menlo','Consolas',monospace\""
    } else {
        ""
    };
    let _ = write!(
        out,
        "<text x=\"{x}\" y=\"{y}\" font-size=\"{}\" fill=\"{}\"{bold}{mono}>{}</text>",
        s.size,
        s.fill,
        escape(t)
    );
}

/// `live`: the background of the dashboard, whose overlays add the states,
/// values and borders. Otherwise the picture stands alone in a document.
fn picture(live: bool) -> String {
    let h = height();
    let mut o = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {W} {h}\" width=\"{W}\" height=\"{h}\" preserveAspectRatio=\"none\" font-family=\"'Noto Sans','Noto Sans KR','Malgun Gothic',sans-serif\"><defs><marker id=\"a\" viewBox=\"0 0 10 8\" refX=\"9\" refY=\"4\" markerWidth=\"6.5\" markerHeight=\"5.5\" orient=\"auto\"><path d=\"M0,0 L10,4 L0,8z\" fill=\"{EDGE}\"/></marker><pattern id=\"g\" width=\"20\" height=\"20\" patternUnits=\"userSpaceOnUse\"><circle cx=\"1.5\" cy=\"1.5\" r=\"1.2\" fill=\"#dde3ea\"/></pattern></defs><rect width=\"{W}\" height=\"{h}\" fill=\"#fff\"/><rect y=\"{TOP}\" width=\"{W}\" height=\"{}\" fill=\"url(#g)\"/><path d=\"M0,{TOP}H{W}\" stroke=\"#c4c4c4\"/>",
        h - TOP
    );
    text(&mut o, 26, 41, &style(24, INK, true, true), "crypto_lake");
    for (i, s) in State::ALL.into_iter().enumerate().filter(|_| live) {
        let x = W - 470 + i as i32 * 116;
        let _ = write!(
            o,
            "<rect x=\"{x}\" y=\"25\" width=\"16\" height=\"16\" rx=\"3\" fill=\"#fff\" stroke=\"{}\" stroke-width=\"3\"/>",
            colour(s)
        );
        text(&mut o, x + 24, 39, &style(15, INK, false, false), s.name());
    }
    for job in Job::ALL {
        let (x, y, w, h) = around(job);
        let _ = write!(
            o,
            "<rect x=\"{x}\" y=\"{y}\" width=\"{w}\" height=\"{h}\" rx=\"10\" fill=\"#e8f1fd\" stroke=\"#a9c7ef\" stroke-width=\"1.4\"/>"
        );
        text(
            &mut o,
            x + 14,
            y + 26,
            &style(17, BLUE, true, true),
            job.title(),
        );
        text(
            &mut o,
            x + 14,
            y + 46,
            &style(14, BLUE, false, false),
            job.schedule(),
        );
    }
    for t in Task::ALL {
        let (x, y) = at(t);
        for a in t.after() {
            let (ax, ay) = at(*a);
            let (x1, y1, y2) = (ax + CARD.0, ay + CARD.1 / 2, y + CARD.1 / 2);
            let m = (x1 + x) / 2;
            let _ = write!(
                o,
                "<path d=\"M{x1},{y1} C{m},{y1} {m},{y2} {},{y2}\" fill=\"none\" stroke=\"{EDGE}\" stroke-width=\"2\" marker-end=\"url(#a)\"/>",
                x - 2
            );
        }
        let _ = write!(
            o,
            "<rect x=\"{x}\" y=\"{y}\" width=\"{}\" height=\"{}\" rx=\"6\" fill=\"#fff\"{}/>",
            CARD.0,
            CARD.1,
            if live {
                String::new()
            } else {
                format!(" stroke=\"{INK}\" stroke-width=\"1.6\"")
            }
        );
        let line = if live { 26 } else { CARD.1 / 2 + 6 };
        text(
            &mut o,
            x + 12,
            y + line,
            &style(16, INK, true, true),
            t.id(),
        );
    }
    o.push_str("</svg>");
    o
}

/// The picture as an address Grafana takes: it must hold `:/`, so percent
/// encoding, not base64.
fn data_uri(svg: &str) -> String {
    let mut o = String::from("data:image/svg+xml;charset=utf-8,");
    for b in svg.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~:/=,;".contains(&b) {
            o.push(char::from(b));
        } else {
            let _ = write!(o, "%{b:02X}");
        }
    }
    o
}

// Dashboard.

fn source() -> Value {
    json!({"type": "prometheus", "uid": "vm"})
}

/// The value of a field without data.
const NONE: i32 = -1;

/// A field of the live overlay: its query and how the value is shown.
struct Field {
    name: String,
    expr: String,
    unit: &'static str,
    decimals: Option<u32>,
    state: bool,
}

fn shown(t: Task) -> (&'static str, Option<u32>) {
    match t.unit() {
        Unit::Rows => ("si:rows", None),
        Unit::Hours => ("suffix: h", Some(0)),
        Unit::Days => ("suffix: d", Some(0)),
        Unit::Files => ("suffix: files", Some(0)),
        Unit::Bytes => ("decbytes", Some(0)),
        Unit::SecondsAgo => ("suffix: s ago", Some(0)),
    }
}

fn fields(t: Task) -> Vec<Field> {
    let (id, (unit, decimals)) = (t.id(), shown(t));
    let status = format!("max(lake_task_status{{task=\"{id}\"}})");
    // The last value belongs to the last OK run: hidden after another.
    let of_run = |m: &str| {
        format!(
            "sum(last_over_time({m}{{task=\"{id}\"}}[{BACK}])) and on() ({status} != 1) and on() ({status} != 3)"
        )
    };
    let value = match t {
        Task::StreamIngest => {
            format!("time() - max(last_over_time(md_collector_heartbeat_ts[{BACK}]))")
        }
        Task::ReferenceIngest => {
            format!("sum(last_over_time(lake_l0_date_bytes{{channel=\"instruments\"}}[{BACK}]))")
        }
        Task::AuditTables => format!("sum(last_over_time(lake_audit_clean_total[{BACK}]))"),
        _ => of_run("lake_task_value"),
    };
    let field = |suffix: &str, expr, unit, decimals, state| Field {
        name: format!("{id}{suffix}"),
        expr,
        unit,
        decimals,
        state,
    };
    let mut f = vec![
        // No status at all is a FAIL.
        field(
            " status",
            format!("{status} or vector(3)"),
            "none",
            Some(0),
            true,
        ),
        field(" value", value, unit, decimals, false),
    ];
    if t.job().unit().is_some() {
        f.push(field(
            " time",
            of_run("lake_task_seconds"),
            "suffix: s",
            Some(0),
            false,
        ));
    }
    f
}

fn job_fields(unit: &str) -> [Field; 2] {
    [
        Field {
            name: format!("{unit} status"),
            expr: format!("max(lake_job_status{{job=\"{unit}\"}}) or vector(3)"),
            unit: "none",
            decimals: Some(0),
            state: true,
        },
        Field {
            name: format!("{unit} end"),
            expr: format!(
                "max(last_over_time(daily_job_last_end_ts{{job=\"{unit}\"}}[{BACK}])) * 1000"
            ),
            unit: "time:MM-DD HH:mm",
            decimals: None,
            state: false,
        },
    ]
}

fn target(i: usize, name: &str, expr: &str) -> Value {
    json!({"refId": format!("Q{i}"), "datasource": source(), "expr": expr, "legendFormat": name,
           "instant": true, "range": false, "format": "time_series"})
}

/// Texts and colours of the four states.
fn state_properties() -> [Value; 2] {
    let map: serde_json::Map<String, Value> = State::ALL
        .iter()
        .map(|s| {
            let v = *s as u8;
            (
                v.to_string(),
                json!({"text": s.name(), "color": colour(*s), "index": v}),
            )
        })
        .collect();
    let steps: Vec<Value> = State::ALL
        .iter()
        .map(|s| {
            let from = if *s == State::Ok {
                Value::Null
            } else {
                json!(*s as u8)
            };
            json!({"value": from, "color": colour(*s)})
        })
        .collect();
    [
        json!([{"type": "value", "options": map}]),
        json!({"mode": "absolute", "steps": steps}),
    ]
}

fn field_override(f: &Field) -> Value {
    let mut p = vec![json!({"id": "unit", "value": f.unit})];
    if let Some(d) = f.decimals {
        p.push(json!({"id": "decimals", "value": d}));
    }
    if f.state {
        let [mappings, thresholds] = state_properties();
        p.push(json!({"id": "mappings", "value": mappings}));
        p.push(json!({"id": "thresholds", "value": thresholds}));
    } else {
        let none =
            json!([{"type": "value", "options": {(NONE.to_string()): {"text": "-", "index": 0}}}]);
        p.push(json!({"id": "mappings", "value": none}));
    }
    json!({"matcher": {"id": "byName", "options": f.name}, "properties": p})
}

/// An overlay at `(x, y, width, height)` of the picture.
fn element(name: String, (x, y, w, h): (i32, i32, i32, i32), rest: Value) -> Value {
    let part = |n: i32, of: i32| 100.0 * f64::from(n) / f64::from(of);
    let full = height();
    let mut e = json!({
        "name": name, "connections": [], "links": [],
        "constraint": {"horizontal": "scale", "vertical": "scale"},
        "background": {"color": {"fixed": "transparent"}},
        "border": {"color": {"fixed": "transparent"}, "width": 0},
        "placement": {"left": part(x, W), "right": part(W - x - w, W), "top": part(y, full),
                      "bottom": part(full - y - h, full), "rotation": 0}});
    if let (Some(e), Value::Object(rest)) = (e.as_object_mut(), rest) {
        e.extend(rest);
    }
    e
}

fn slot(field: &str, place: (i32, i32, i32, i32), size: i32) -> Value {
    element(
        format!("text {field}"),
        place,
        json!({"type": "metric-value", "config": {"align": "left", "valign": "middle", "size": size,
               "color": {"field": field, "fixed": INK}, "text": {"mode": "field", "field": field, "fixed": ""}}}),
    )
}

fn canvas() -> Value {
    let (mut all, mut elements) = (Vec::new(), Vec::new());
    for job in Job::ALL {
        let Some(unit) = job.unit() else { continue };
        let (x, y, w, _) = around(job);
        for (f, dx) in job_fields(unit).into_iter().zip([w - 114; 2]) {
            let (dy, size) = if f.state { (8, 17) } else { (32, 14) };
            elements.push(slot(&f.name, (x + dx, y + dy, 112, 24), size));
            all.push(f);
        }
    }
    for t in Task::ALL {
        let (x, y) = at(t);
        for (i, f) in fields(t).into_iter().enumerate() {
            if f.state {
                elements.push(element(
                    format!("box {}", f.name),
                    (x, y, CARD.0, CARD.1),
                    json!({"type": "rectangle", "border": {"color": {"field": f.name, "fixed": INK}, "width": 3, "radius": 6},
                           "config": {"align": "center", "valign": "middle", "color": {"fixed": "transparent"},
                                      "text": {"mode": "fixed", "fixed": ""}}}),
                ));
            }
            let place = [(12, 36, 90, 24), (12, 60, 124, 24), (138, 60, 54, 24)][i];
            elements.push(slot(
                &f.name,
                (x + place.0, y + place.1, place.2, place.3),
                if f.state { 17 } else { 14 },
            ));
            all.push(f);
        }
    }
    let targets: Vec<Value> = all
        .iter()
        .enumerate()
        .map(|(i, f)| {
            // The canvas needs every field: -1 is shown as "-".
            if f.state {
                target(i, &f.name, &f.expr)
            } else {
                target(i, &f.name, &format!("{} or vector({NONE})", f.expr))
            }
        })
        .collect();
    let overrides: Vec<Value> = all.iter().map(field_override).collect();
    json!({
        "id": 1, "type": "canvas", "title": "DAG · times in UTC", "datasource": source(), "targets": targets,
        "gridPos": {"x": 0, "y": 11, "w": 24, "h": 14},
        "fieldConfig": {"defaults": {"noValue": "-", "color": {"mode": "thresholds"},
            "thresholds": {"mode": "absolute", "steps": [{"value": null, "color": MUTED}]}}, "overrides": overrides},
        "options": {"inlineEditing": false, "showAdvancedTypes": true, "panZoom": false, "infinitePan": false,
            "zoomToContent": false,
            "root": {"type": "frame", "name": "root", "elements": elements,
                "constraint": {"horizontal": "left", "vertical": "top"},
                "placement": {"top": 0, "left": 0, "width": 100, "height": 100},
                "border": {"color": {"fixed": "transparent"}},
                "background": {"color": {"fixed": "#ffffff"},
                    "image": {"mode": "fixed", "fixed": data_uri(&picture(true)), "field": ""}, "size": "fill"}}}})
}

/// One line per job and task, one cell per day: the worst result recorded
/// that day. A point covers the day after it, so that today is there.
fn history() -> Value {
    let mut lines: Vec<(String, String)> = Vec::new();
    for job in Job::ALL {
        let Some(unit) = job.unit() else { continue };
        lines.push((
            job.title().to_string(),
            format!(
                "3 * (1 - min(min_over_time(daily_job_last_ok{{job=\"{unit}\"}}[1d] offset -1d)))"
            ),
        ));
        for t in Task::ALL.into_iter().filter(|t| t.job() == job) {
            let id = t.id();
            lines.push((
                format!("  {id}"),
                format!("max(max_over_time(lake_task_state{{task=\"{id}\"}}[1d] offset -1d))"),
            ));
        }
    }
    let targets: Vec<Value> = lines
        .iter()
        .enumerate()
        .map(|(i, (name, expr))| {
            json!({"refId": format!("Q{i}"), "datasource": source(), "expr": expr, "legendFormat": name,
                   "instant": false, "range": true, "interval": "1d"})
        })
        .collect();
    let [mappings, thresholds] = state_properties();
    json!({
        "id": 2, "type": "status-history", "title": "Runs · worst result of the day · blank = no run",
        "datasource": source(), "targets": targets, "interval": "1d", "timeFrom": "21d",
        "gridPos": {"x": 0, "y": 25, "w": 24, "h": 11},
        "fieldConfig": {"defaults": {"mappings": mappings, "thresholds": thresholds, "color": {"mode": "thresholds"},
            "custom": {"fillOpacity": 90, "lineWidth": 0}}, "overrides": []},
        "options": {"showValue": "never", "rowHeight": 0.8, "colWidth": 0.8, "tooltip": {"mode": "single"},
            "legend": {"showLegend": false, "displayMode": "list", "placement": "bottom"}}})
}

fn board() -> Value {
    let mut board: Value = serde_json::from_str(COMMITTED).expect("crypto.json is JSON");
    for made in [canvas(), history()] {
        // Without the panel the DAG would leave the board unnoticed.
        *board["panels"]
            .as_array_mut()
            .and_then(|all| all.iter_mut().find(|p| p["id"] == made["id"]))
            .expect("crypto.json has the panels 1 and 2") = made.clone();
    }
    board
}

// Document.

fn doc() -> String {
    let mut o = String::from(
        "# 레이크 DAG\n\n> 자동 생성 문서다. 고치려면 `crates/lake-dag/src/lib.rs`를 고치고 `cargo run -p xtask -- docs`를 실행한다.\n\n```mermaid\nflowchart LR\n",
    );
    for job in Job::ALL {
        let _ = writeln!(
            o,
            "  subgraph {job:?}[\"{} · {}\"]",
            job.title(),
            job.schedule()
        );
        for t in Task::ALL.into_iter().filter(|t| t.job() == job) {
            let _ = writeln!(o, "    {}", t.id());
        }
        o.push_str("  end\n");
    }
    for t in Task::ALL {
        for a in t.after() {
            let _ = writeln!(o, "  {} --> {}", a.id(), t.id());
        }
    }
    let _ = write!(
        o,
        "```\n\n| 작업 | 프로그램 | FAIL: 이 시간 넘게 결과 없음 | WARN: 값이 7일 중앙값의 1/{VALUE_FACTOR}보다 작거나 {VALUE_FACTOR}배보다 큼 |\n|---|---|---|---|\n"
    );
    for t in Task::ALL {
        let age = match t {
            Task::StreamIngest => format!("{STREAM_FAIL_S}초(WARN {STREAM_WARN_S}초)"),
            Task::ReferenceIngest => "마지막으로 만든 날짜에 없음".to_string(),
            _ => format!("{}시간", t.max_age_h()),
        };
        let steady = if t.steady_value() {
            "봄"
        } else {
            "보지 않음"
        };
        let _ = writeln!(
            o,
            "| `{}` | {} | {age} | {steady} |",
            t.id(),
            t.job().title()
        );
    }
    o.push_str("\n## 작업마다의 약속\n\n| 작업 | 입력 | 출력 | 지켜야 하는 조건 | 실패하면 |\n|---|---|---|---|---|\n");
    for t in Task::ALL {
        let c = t.contract();
        let _ = writeln!(
            o,
            "| `{}` | {} | {} | {} | {} |",
            t.id(),
            c.input,
            c.output,
            c.holds,
            c.on_fail
        );
    }
    let _ = write!(
        o,
        "\n## 상태\n\n- FAIL: 작업이 실패를 기록했거나 위 시간 안에 결과가 없다.\n- WARN: 성공했지만 값이 위 범위를 벗어났거나, {SLOW_MIN_S}초를 넘고 7일 중앙값의 {SLOW_FACTOR}배보다 오래 걸렸다.\n- SKIPPED: 같은 실행의 다른 작업이나 프로그램 자체가 실패해서 끝내지 못했다. 할 일이 없던 작업은 앞 결과를 그대로 둔다.\n- OK: 나머지.\n"
    );
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cards_stay_on_the_picture_apart_and_inside_their_job() {
        for t in Task::ALL {
            let (x, y) = at(t);
            let (jx, jy, jw, jh) = around(t.job());
            assert!(
                x >= jx && x + CARD.0 <= jx + jw && y >= jy + 50 && y + CARD.1 <= jy + jh,
                "{t:?}"
            );
            assert!(jx >= 0 && jx + jw <= W, "{t:?}");
            for o in Task::ALL.into_iter().filter(|o| *o != t) {
                let (ox, oy) = at(o);
                assert!(
                    (x - ox).abs() >= CARD.0 || (y - oy).abs() >= CARD.1,
                    "{t:?} over {o:?}"
                );
            }
        }
        for (i, a) in Job::ALL.into_iter().enumerate() {
            for b in &Job::ALL[i + 1..] {
                let (a, b) = (around(a), around(*b));
                assert!(a.0 + a.2 <= b.0, "{a:?} over {b:?}");
            }
        }
    }

    #[test]
    fn the_picture_address_holds_no_byte_that_ends_it() {
        let u = data_uri("<a b=\"ㄱ\"/>");
        assert_eq!(
            u,
            "data:image/svg+xml;charset=utf-8,%3Ca%20b=%22%E3%84%B1%22/%3E"
        );
    }
}
