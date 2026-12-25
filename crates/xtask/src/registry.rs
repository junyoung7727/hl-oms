//! Registry: review items, decisions, contracts, claims, assumptions.
//!
//! `cargo run -p xtask -- docs` loads `registry/*.toml`, checks that every
//! cross-reference points at something that exists (an id, a file, a test, an
//! event name), joins the claims with the latest verification results, and
//! writes `docs/generated/requirements.md` and the data files the dashboard
//! reads under `dashboard/data/`.
//!
//! A claim's status is computed, never written by hand:
//!
//! - passed: every test it names ran and passed, for the current source digest
//! - failed: at least one of them failed
//! - not run: at least one of them has no result, or only a result of a
//!   different source digest (an old result never counts)

use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

fn load(root: &Path, file: &str, key: &str) -> Result<Vec<Value>, String> {
    let path = root.join("registry").join(file);
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let v: toml::Value = toml::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    let j = serde_json::to_value(v).map_err(|e| e.to_string())?;
    Ok(j.get(key).and_then(|a| a.as_array()).cloned().unwrap_or_default())
}

fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(|x| x.as_str()).unwrap_or("")
}

fn list(v: &Value, k: &str) -> Vec<String> {
    v.get(k)
        .and_then(|x| x.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
        .unwrap_or_default()
}

fn ids(items: &[Value], what: &str, errors: &mut Vec<String>) -> BTreeSet<String> {
    let mut set = BTreeSet::new();
    for i in items {
        let id = s(i, "id").to_string();
        if id.is_empty() {
            errors.push(format!("{what}: an entry has no id"));
        } else if !set.insert(id.clone()) {
            errors.push(format!("{what}: duplicate id {id}"));
        }
    }
    set
}

/// Event names, read from the `Event::name` function in the core.
fn event_names(root: &Path) -> BTreeSet<String> {
    let text = std::fs::read_to_string(root.join("crates/oms-core/src/event.rs")).unwrap_or_default();
    text.lines()
        .filter(|l| l.trim_start().starts_with("Event::"))
        .filter_map(|l| l.split("=> \"").nth(1))
        .filter_map(|r| r.split('"').next())
        .map(String::from)
        .collect()
}

/// All test function names found in the sources of one suite.
fn test_names(root: &Path, dirs: &[&str]) -> BTreeSet<String> {
    fn walk(p: &Path, out: &mut BTreeSet<String>) {
        let Ok(rd) = std::fs::read_dir(p) else { return };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs") {
                let text = std::fs::read_to_string(&p).unwrap_or_default();
                for line in text.lines() {
                    // `async fn` too: a test under `#[tokio::test]`.
                    let declaration = line.trim_start().trim_start_matches("async ");
                    if let Some(rest) = declaration.strip_prefix("fn ") {
                        if let Some(name) = rest.split(['(', '<']).next() {
                            out.insert(name.trim().to_string());
                        }
                    }
                }
            }
        }
    }
    let mut out = BTreeSet::new();
    for d in dirs {
        walk(&root.join(d), &mut out);
    }
    out
}

fn suite_dirs(suite: &str) -> Option<&'static [&'static str]> {
    Some(match suite {
        "core" => &["crates/oms-core/src", "crates/oms-core/tests"],
        "journal" => &["crates/oms-journal/src", "crates/oms-journal/tests"],
        "api" => &["crates/oms-api/src"],
        "sim" | "sim-extended" => &["crates/oms-sim/src", "crates/oms-sim/tests"],
        "node-unit" => &["crates/oms-node/src", "crates/oms-node/tests"],
        "alert" => &["crates/alert-direct/src", "crates/alert-direct/tests"],
        "watcher" => &["crates/watcher/src", "crates/watcher/tests", "crates/watcher-conformance/tests"],
        "pipeline" => &["crates/oms-node/src", "crates/oms-node/tests"],
        "e2e" | "kills-extended" => &["crates/oms-node/tests"],
        "hl-live" | "bybit-testnet" => &["crates/oms-node/tests"],
        "joint" => &["crates/oms-node/tests"],
        _ => return None,
    })
}

struct Evidence {
    digest: String,
    results: BTreeMap<String, String>,
    raw: Value,
    perf: Vec<Value>,
    mutants: Option<Value>,
}

fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

fn load_evidence(root: &Path) -> Evidence {
    let raw = read_json(&root.join("evidence/latest/results.json")).unwrap_or(Value::Null);
    let mut results = BTreeMap::new();
    for suite in raw.get("suites").and_then(|x| x.as_array()).into_iter().flatten() {
        let name = s(suite, "name");
        for t in suite.get("tests").and_then(|x| x.as_array()).into_iter().flatten() {
            results.insert(format!("{name}/{}", s(t, "name")), s(t, "result").to_string());
        }
    }
    if let Some(p) = raw.get("core_purity") {
        results.insert(
            "source/core_purity".into(),
            if p == "ok" { "passed" } else { "failed" }.into(),
        );
    }
    if let Some(scripts) = raw.get("source_scripts").and_then(|x| x.as_object()) {
        for (name, r) in scripts {
            results.insert(format!("source/{name}"), if r == "ok" { "passed" } else { "failed" }.into());
        }
    }
    let mut perf = Vec::new();
    if let Ok(rd) = std::fs::read_dir(root.join("evidence/perf")) {
        let mut paths: Vec<_> = rd.flatten().map(|e| e.path()).collect();
        paths.sort();
        for p in paths {
            if let Some(v) = read_json(&p) {
                perf.push(v);
            }
        }
    }
    Evidence {
        digest: s(&raw, "source_digest").to_string(),
        results,
        raw,
        perf,
        mutants: read_json(&root.join("evidence/mutants.json")),
    }
}

/// Judges a measurement claim from a perf report. Returns (status, detail).
fn judge_perf(claim_id: &str, test: &str, ev: &Evidence, digest: &str) -> (String, String) {
    let label = test.trim_start_matches("perf/");
    let Some(report) = ev.perf.iter().find(|r| s(r, "label") == label) else {
        return ("not_run".into(), format!("no evidence/perf/{label}.json"));
    };
    let fresh = s(report, "build").contains(digest);
    let stale = |st: &str| if fresh { st.to_string() } else { "stale".to_string() };
    if label == "recovery" {
        let (n, ms) = (
            report.get("records_replayed").and_then(|x| x.as_u64()).unwrap_or(0),
            report.get("elapsed_ms").and_then(|x| x.as_u64()).unwrap_or(u64::MAX),
        );
        let ok = n >= 50_000 && ms <= 5_000;
        return (stale(if ok { "passed" } else { "failed" }), format!("{n} records replayed in {ms} ms"));
    }
    if label.starts_with("fsync-") || label == "core-bench" {
        // A measurement kept as evidence, not a criterion: it counts as
        // present when it was taken from this source.
        let text = report
            .get("results")
            .and_then(|x| x.as_array())
            .map(|rs| {
                rs.iter()
                    .map(|r| format!("{}: p50 {} p99 {} {}", s(r, "name"), r["p50"], r["p99"], s(r, "unit")))
                    .collect::<Vec<_>>()
                    .join("; ")
            })
            .unwrap_or_default();
        return (stale("passed"), text);
    }
    let runs = report.get("runs").and_then(|x| x.as_array()).cloned().unwrap_or_default();
    let default_limits = label.ends_with("default-limits");
    let mut detail = Vec::new();
    let mut ok = !runs.is_empty();
    let mut relevant = 0;
    for r in &runs {
        let load = &r["load"];
        let rate = load["offered_rate"].as_u64().unwrap_or(0);
        let p99 = load["latency_intended_to_response"]["p99"].as_u64().unwrap_or(u64::MAX);
        let unanswered = load["unanswered"].as_u64().unwrap_or(1);
        let errors = load["errors"].as_object().map(|o| o.len()).unwrap_or(0);
        let hw = r["queues"]["high_water"].as_array().cloned().unwrap_or_default();
        let cap = r["queues"]["capacity"].as_array().cloned().unwrap_or_default();
        let within = hw.iter().zip(cap.iter()).all(|(h, c)| h.as_u64() <= c.as_u64());
        match claim_id {
            "V-PERF-1" if rate <= 200 => {
                relevant += 1;
                ok &= p99 <= 20_000 && unanswered == 0 && errors == 0;
                detail.push(format!("{rate}/s: p99 {:.2} ms, unanswered {unanswered}, error kinds {errors}", p99 as f64 / 1000.0));
            }
            "V-PERF-2" if rate >= 2000 && default_limits => {
                // Shipped limits: the excess must be refused, answered, and
                // leave no record. The core's counters are rebuilt from the
                // journal, so they count exactly the recorded decisions.
                relevant += 1;
                let refused = load["errors"]["Overloaded"].as_u64().unwrap_or(0);
                let only_overloaded = load["errors"].as_object().is_some_and(|o| o.keys().all(|k| k == "Overloaded"));
                let decided = r["core_stats"]["accepted"].as_u64().unwrap_or(0) + r["core_stats"]["rejected"].as_u64().unwrap_or(0);
                let answered_by_core = load["accepted"].as_u64().unwrap_or(0) + load["rejected"].as_u64().unwrap_or(0);
                let no_record = decided == answered_by_core;
                ok &= unanswered == 0 && within && refused > 0 && only_overloaded && no_record;
                detail.push(format!(
                    "{rate}/s with shipped limits: {refused} refused as overloaded, {answered_by_core} decided by the core, {decided} decisions in the journal, unanswered {unanswered}, queues within capacity: {within}"
                ));
            }
            // A comparison or a plain measurement kept as evidence: no
            // criterion, only that it exists for this source.
            "V-PERF-4" => {
                relevant += 1;
                detail.push(format!("{rate}/s [{}]: p99 {:.2} ms, unanswered {unanswered}, error kinds {errors}", s(report, "commit_layout"), p99 as f64 / 1000.0));
            }
            "V-PERF-2" if rate >= 2000 && !default_limits => {
                relevant += 1;
                ok &= unanswered == 0 && within;
                detail.push(format!("{rate}/s [{}, limits lifted]: p99 {:.2} ms, unanswered {unanswered}, queues within capacity: {within}, error kinds {errors}", s(report, "commit_layout"), p99 as f64 / 1000.0));
            }
            _ => {}
        }
    }
    if relevant == 0 {
        return ("not_run".into(), "no run at the required rate".into());
    }
    (stale(if ok { "passed" } else { "failed" }), detail.join("; "))
}

fn claim_status(claim: &Value, ev: &Evidence, digest: &str) -> (String, Vec<Value>) {
    let mut per_test = Vec::new();
    let (mut failed, mut missing) = (false, false);
    for t in list(claim, "tests") {
        let (result, detail) = if t.starts_with("perf/") {
            judge_perf(s(claim, "id"), &t, ev, digest)
        } else if t == "mutants/all" {
            match &ev.mutants {
                None => ("not_run".to_string(), "no evidence/mutants.json".to_string()),
                Some(m) => {
                    let all = m.get("mutants").and_then(|x| x.as_array()).cloned().unwrap_or_default();
                    let survived: Vec<&str> = all.iter().filter(|x| x["killed"] != true).map(|x| s(x, "id")).collect();
                    let fresh = s(m, "source_digest") == digest;
                    let st = if !fresh {
                        "stale"
                    } else if survived.is_empty() && !all.is_empty() {
                        "passed"
                    } else {
                        "failed"
                    };
                    (st.to_string(), format!("{} mutants, survived: {survived:?}", all.len()))
                }
            }
        } else {
            match ev.results.get(&t) {
                Some(r) if ev.digest != digest => ("stale".to_string(), format!("last result: {r}")),
                Some(r) => (r.clone(), String::new()),
                None => ("not_run".to_string(), String::new()),
            }
        };
        // Only a result of the current source counts.
        let (result, detail) = if result == "stale" {
            ("not_run".to_string(), format!("result of another source, not counted ({detail})"))
        } else {
            (result, detail)
        };
        match result.as_str() {
            "failed" => failed = true,
            "not_run" | "ignored" => missing = true,
            _ => {}
        }
        per_test.push(json!({ "test": t, "result": result, "detail": detail }));
    }
    let status = if failed {
        "failed"
    } else if missing || per_test.is_empty() {
        "not_run"
    } else {
        "passed"
    };
    (status.to_string(), per_test)
}

fn cell(text: &str) -> String {
    text.replace('|', "\\|").replace('\n', " ")
}

fn ko_status(st: &str) -> &'static str {
    match st {
        "passed" => "통과",
        "failed" => "실패",
        "not_run" => "미실행",
        "stale" => "이전 버전 결과",
        _ => "알 수 없음",
    }
}

/// Checks the registry: every id, file, event and test function it names
/// exists. Without `docs` that is all (`xtask registry`, in CI), and no
/// document is read. With it the explanation is checked too and the generated
/// files are written.
pub fn run(root: &Path, docs: bool) -> i32 {
    let mut errors: Vec<String> = Vec::new();
    let mut get = |file: &str, key: &str| match load(root, file, key) {
        Ok(v) => v,
        Err(e) => {
            errors.push(e);
            Vec::new()
        }
    };
    let sources = get("sources.toml", "source");
    let mut considerations = get("considerations-general.toml", "item");
    considerations.extend(get("considerations-domain.toml", "item"));
    considerations.extend(get("considerations-project.toml", "item"));
    let decisions = get("decisions.toml", "adr");
    let contracts = get("contracts.toml", "contract");
    let claims = get("claims.toml", "claim");
    let assumptions = get("assumptions.toml", "assumption");
    let user_decisions = get("user-decisions.toml", "decision");
    let paths = get("paths.toml", "path");
    let coverage = get("coverage.toml", "row");
    let requirements = get("requirements.toml", "requirement");

    let source_ids = ids(&sources, "sources", &mut errors);
    ids(&considerations, "considerations", &mut errors);
    let adr_ids = ids(&decisions, "decisions", &mut errors);
    let contract_ids = ids(&contracts, "contracts", &mut errors);
    let claim_ids = ids(&claims, "claims", &mut errors);
    let assumption_ids = ids(&assumptions, "assumptions", &mut errors);
    ids(&requirements, "requirements", &mut errors);
    ids(&user_decisions, "user decisions", &mut errors);

    let exists = |p: &str| root.join(p).exists();
    let check_refs = |owner: &str, item: &Value, errors: &mut Vec<String>| {
        for a in list(item, "adr") {
            if !adr_ids.contains(&a) {
                errors.push(format!("{owner}: unknown decision {a}"));
            }
        }
        for c in list(item, "contracts") {
            if !contract_ids.contains(&c) {
                errors.push(format!("{owner}: unknown contract {c}"));
            }
        }
        for c in list(item, "claims") {
            if !claim_ids.contains(&c) {
                errors.push(format!("{owner}: unknown claim {c}"));
            }
        }
        for c in list(item, "code") {
            if !exists(&c) {
                errors.push(format!("{owner}: no such file {c}"));
            }
        }
        for c in list(item, "sources") {
            if !source_ids.contains(&c) {
                errors.push(format!("{owner}: unknown source {c}"));
            }
        }
    };
    let consideration_ids: Vec<String> = considerations.iter().map(|i| s(i, "id").to_string()).collect();
    for (n, row) in coverage.iter().enumerate() {
        let owner = format!("coverage row {} ({} / {})", n + 1, s(row, "source"), s(row, "element"));
        if !source_ids.contains(s(row, "source")) {
            errors.push(format!("{owner}: unknown source"));
        }
        let status = s(row, "status");
        if !["다룸", "비적용", "보류", "미검토"].contains(&status) {
            errors.push(format!("{owner}: status {status:?} is not one of 다룸, 비적용, 보류, 미검토"));
        }
        let items = list(row, "items");
        for i in &items {
            if !consideration_ids.contains(i) {
                errors.push(format!("{owner}: unknown item {i}"));
            }
        }
        if status == "다룸" && items.is_empty() {
            errors.push(format!("{owner}: covered but names no item"));
        }
        if status != "다룸" && s(row, "note").is_empty() {
            errors.push(format!("{owner}: needs a note (reason, or impact and condition to resume)"));
        }
    }
    for i in &considerations {
        let id = s(i, "id");
        check_refs(id, i, &mut errors);
        for (field, allowed) in [
            ("layer", &["general", "domain", "project"][..]),
            ("applicability", &["적용", "조건부", "비적용"][..]),
            ("design", &["결정", "미결", "해당없음"][..]),
            ("impl", &["구현", "부분", "미구현", "해당없음"][..]),
            ("verify", &["검증", "부분", "미검증", "해당없음"][..]),
        ] {
            if !allowed.contains(&s(i, field)) {
                errors.push(format!("{id}: {field} = {:?} is not one of {allowed:?}", s(i, field)));
            }
        }
        // A status other than fully done must say what is open.
        let incomplete = ["미결", "부분", "미구현", "미검증"]
            .iter()
            .any(|x| [s(i, "design"), s(i, "impl"), s(i, "verify")].contains(x));
        if incomplete && s(i, "open").is_empty() {
            errors.push(format!("{id}: not fully done but has no `open` text"));
        }
        // The brief asks for a reason with every applicability judgement, and
        // for impact, resolution and stage with everything left open.
        if s(i, "reason").is_empty() {
            errors.push(format!("{id}: no `reason` for its applicability"));
        }
        let open = s(i, "open");
        if !open.is_empty() {
            for marker in ["영향:", "해소:", "단계:"] {
                if !open.contains(marker) {
                    errors.push(format!("{id}: `open` does not state {marker}"));
                }
            }
        }
        if s(i, "verify") == "검증" && list(i, "claims").is_empty() {
            errors.push(format!("{id}: marked verified but names no claim"));
        }
    }
    for d in &decisions {
        // A decision is never edited; a later one replaces it.
        let by = s(d, "replaced_by");
        if !by.is_empty() && (by == s(d, "id") || !adr_ids.contains(by)) {
            errors.push(format!("{}: replaced_by names no other decision: {by}", s(d, "id")));
        }
    }
    let events = event_names(root);
    let mut event_index: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for c in &contracts {
        let id = s(c, "id");
        check_refs(id, c, &mut errors);
        // A contract names a document only when it has one (C-TAIL).
        if !s(c, "file").is_empty() && !exists(s(c, "file")) {
            errors.push(format!("{id}: no such file {}", s(c, "file")));
        }
        for e in list(c, "events") {
            if !events.contains(&e) {
                errors.push(format!("{id}: unknown event {e}"));
            }
            event_index.entry(e).or_default().push(id.to_string());
        }
    }
    for p in &paths {
        for e in list(p, "steps") {
            if !events.contains(&e) {
                errors.push(format!("{}: unknown event {e}", s(p, "id")));
            }
        }
    }
    for e in &events {
        if !event_index.contains_key(e) {
            errors.push(format!("event {e} is not covered by any contract"));
        }
    }
    let mut test_cache: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for c in &claims {
        let id = s(c, "id");
        for t in list(c, "tests") {
            let Some((suite, name)) = t.split_once('/') else {
                errors.push(format!("{id}: test {t} has no suite"));
                continue;
            };
            if matches!(suite, "perf" | "mutants" | "source") {
                continue;
            }
            let Some(dirs) = suite_dirs(suite) else {
                errors.push(format!("{id}: unknown suite {suite}"));
                continue;
            };
            let names = test_cache.entry(suite.to_string()).or_insert_with(|| test_names(root, dirs));
            let last = name.rsplit("::").next().unwrap_or(name);
            if !names.contains(last) {
                errors.push(format!("{id}: no test function {last} in suite {suite}"));
            }
        }
        for f in ["statement", "why", "level", "scope", "real", "simulated", "faults", "criterion", "repro", "supports", "not_covered"] {
            if s(c, f).is_empty() {
                errors.push(format!("{id}: field {f} is empty"));
            }
        }
    }
    check_requirements(&requirements, &claims, &claim_ids, &mut errors);
    if docs {
        check_explanation(root, &claim_ids, &assumption_ids, &mut errors);
    }
    if !errors.is_empty() {
        eprintln!("registry has {} problems:", errors.len());
        for e in &errors {
            eprintln!("  - {e}");
        }
        return 1;
    }
    if !docs {
        println!("registry: ok ({} claims)", claims.len());
        return 0;
    }

    // ---- join with evidence --------------------------------------------------
    let digest = crate::digest::source_digest(root);
    let ev = load_evidence(root);
    let mut claims_out = Vec::new();
    let mut claim_state: BTreeMap<String, String> = BTreeMap::new();
    for c in &claims {
        let (status, tests) = claim_status(c, &ev, &digest);
        claim_state.insert(s(c, "id").to_string(), status.clone());
        let mut c = c.clone();
        c["status"] = json!(status);
        c["results"] = json!(tests);
        claims_out.push(c);
    }
    // A review item marked verified whose claims did not all pass is reported.
    let mut inconsistent = Vec::new();
    for i in &considerations {
        if s(i, "verify") == "검증" {
            let bad: Vec<String> = list(i, "claims")
                .into_iter()
                .filter(|c| claim_state.get(c).is_some_and(|st| st != "passed"))
                .collect();
            if !bad.is_empty() {
                inconsistent.push(json!({ "item": s(i, "id"), "claims_not_passed": bad }));
            }
        }
    }

    let count = |field: &str, value: &str| considerations.iter().filter(|i| s(i, field) == value).count();
    let summary = json!({
        "considerations": considerations.len(),
        "by_layer": { "general": count("layer", "general"), "domain": count("layer", "domain"), "project": count("layer", "project") },
        "applicability": { "적용": count("applicability", "적용"), "조건부": count("applicability", "조건부"), "비적용": count("applicability", "비적용") },
        "design": { "결정": count("design", "결정"), "미결": count("design", "미결"), "해당없음": count("design", "해당없음") },
        "impl": { "구현": count("impl", "구현"), "부분": count("impl", "부분"), "미구현": count("impl", "미구현"), "해당없음": count("impl", "해당없음") },
        "verify": { "검증": count("verify", "검증"), "부분": count("verify", "부분"), "미검증": count("verify", "미검증"), "해당없음": count("verify", "해당없음") },
        "claims": claims.len(),
        "claims_by_status": {
            "passed": claim_state.values().filter(|x| *x == "passed").count(),
            "failed": claim_state.values().filter(|x| *x == "failed").count(),
            "not_run": claim_state.values().filter(|x| *x == "not_run").count(),
            "stale": claim_state.values().filter(|x| *x == "stale").count(),
        },
        "verified_items_with_unpassed_claims": inconsistent,
    });

    // ---- dashboard data ------------------------------------------------------
    let data_dir = root.join("dashboard/data");
    let _ = std::fs::create_dir_all(&data_dir);
    let registry = json!({
        "generated_at_us": oms_api::client::now_us(),
        "source_digest": digest,
        "evidence_digest": ev.digest,
        "summary": summary,
        "sources": sources,
        "considerations": considerations,
        "decisions": decisions,
        "contracts": contracts,
        "claims": claims_out,
        "assumptions": assumptions,
        "user_decisions": user_decisions,
        "paths": paths,
        "coverage": coverage,
        "requirements": requirements,
        "event_index": event_index,
    });
    let write = |name: &str, v: &Value| {
        let _ = std::fs::write(data_dir.join(name), serde_json::to_string(v).unwrap_or_default());
    };
    write("registry.json", &registry);
    write("evidence.json", &ev.raw);
    write("perf.json", &json!(ev.perf));
    write("mutants.json", ev.mutants.as_ref().unwrap_or(&Value::Null));

    // ---- generated document ----------------------------------------------------
    let gen_dir = root.join("docs/generated");
    let _ = std::fs::create_dir_all(&gen_dir);
    let _ = std::fs::write(gen_dir.join("requirements.md"), requirements_view(&requirements, &claims_out, &claim_state, &digest));
    for (path, text) in crate::dag::files().into_iter().chain(crate::erd::files()) {
        if let Err(e) = std::fs::write(root.join(path), text) {
            eprintln!("{path}: {e}");
            return 1;
        }
    }

    println!("{}", serde_json::to_string_pretty(&summary).unwrap_or_default());
    0
}

/// The suite whose tests run against the real Bybit testnet. Only claims whose
/// tests are all in it may stand in a requirement's `bybit` column.
const BYBIT_SUITE: &str = "bybit-testnet";

fn check_requirements(requirements: &[Value], claims: &[Value], claim_ids: &BTreeSet<String>, errors: &mut Vec<String>) {
    let tests_of = |id: &str| claims.iter().find(|c| s(c, "id") == id).map(|c| list(c, "tests")).unwrap_or_default();
    for r in requirements {
        let id = s(r, "id");
        for f in ["text", "source", "boundary", "gap"] {
            if s(r, f).is_empty() {
                errors.push(format!("{id}: field {f} is empty"));
            }
        }
        for col in ["logic", "bybit"] {
            for c in list(r, col) {
                if !claim_ids.contains(&c) {
                    errors.push(format!("{id}: {col} names unknown claim {c}"));
                }
            }
        }
        for c in list(r, "logic") {
            let tests = tests_of(&c);
            if !tests.is_empty() && tests.iter().all(|t| t.starts_with(&format!("{BYBIT_SUITE}/"))) {
                errors.push(format!("{id}: logic column names {c}, whose tests all run on the real venue"));
            }
        }
        for c in list(r, "bybit") {
            let tests = tests_of(&c);
            if tests.is_empty() || !tests.iter().all(|t| t.starts_with(&format!("{BYBIT_SUITE}/"))) {
                errors.push(format!("{id}: bybit column names {c}, whose tests are not all in suite {BYBIT_SUITE}"));
            }
        }
        if r.get("untested").and_then(|x| x.as_array()).is_none() {
            errors.push(format!("{id}: no `untested` list"));
        }
    }
}

fn git(root: &Path, args: &[&str]) -> Option<String> {
    let out = std::process::Command::new("git").arg("-C").arg(root).args(args).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// IDs of one kind (`V-` claims, `A-` assumptions) found in a line of text.
fn ids_in(line: &str, prefix: &str) -> Vec<String> {
    line.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
        .filter(|w| w.starts_with(prefix) && w.len() > prefix.len())
        .map(|w| w.trim_end_matches('-').to_string())
        .collect()
}

/// docs/explanation.md: the first line names the commit it describes, and
/// every situation names the claims that check it and the assumptions it
/// rests on. All of them must exist.
fn check_explanation(root: &Path, claim_ids: &BTreeSet<String>, assumption_ids: &BTreeSet<String>, errors: &mut Vec<String>) {
    const FILE: &str = "docs/explanation.md";
    let Ok(text) = std::fs::read_to_string(root.join(FILE)) else {
        errors.push(format!("{FILE}: missing"));
        return;
    };
    let first = text.lines().next().unwrap_or("");
    let commit = first
        .strip_prefix("> 이 설명은 커밋 `")
        .and_then(|r| r.split_once("` 기준이다."))
        .map(|(c, _)| c.to_string())
        .unwrap_or_default();
    if commit.is_empty() {
        errors.push(format!("{FILE}: the first line must be \"> 이 설명은 커밋 `<sha>` 기준이다.\""));
    } else if git(root, &["rev-parse", "--verify", "--quiet", &format!("{commit}^{{commit}}")]).is_none() {
        errors.push(format!("{FILE}: commit {commit} is not in this repository's history"));
    } else if let Some(n) = git(root, &["rev-list", "--count", &format!("{commit}..HEAD"), "--", "crates", ":!crates/xtask"]) {
        if n != "0" {
            // A warning, not a failure: the code moved since the text was checked.
            // xtask is left out: it builds documents, it does not trade.
            eprintln!("::warning file={FILE}::crates/ changed in {n} commits after {commit}, the commit this explanation describes");
        }
    }
    let mut sections = 0;
    let mut section = String::new();
    let mut has_tests = true;
    for line in text.lines() {
        if let Some(h) = line.strip_prefix("## ") {
            if !has_tests {
                errors.push(format!("{FILE}: section {section:?} has no `- 시험:` line"));
            }
            section = h.to_string();
            sections += 1;
            has_tests = false;
        }
        if let Some(rest) = line.strip_prefix("- 시험:") {
            let found = ids_in(rest, "V-");
            if found.is_empty() {
                errors.push(format!("{FILE}: section {section:?} names no claim"));
            }
            for c in found {
                if !claim_ids.contains(&c) {
                    errors.push(format!("{FILE}: section {section:?} names unknown claim {c}"));
                }
            }
            has_tests = true;
        }
        if let Some(rest) = line.strip_prefix("- 가정과 상태:") {
            for a in ids_in(rest, "A-") {
                if !assumption_ids.contains(&a) {
                    errors.push(format!("{FILE}: section {section:?} names unknown assumption {a}"));
                }
            }
        }
    }
    if !has_tests {
        errors.push(format!("{FILE}: section {section:?} has no `- 시험:` line"));
    }
    if sections == 0 {
        errors.push(format!("{FILE}: no situation (`## `) found"));
    }
}

/// One view per requirement: what checks it on the logic (core and doubles)
/// and on the real Bybit testnet, with results of the current source only.
fn requirements_view(requirements: &[Value], claims_out: &[Value], claim_state: &BTreeMap<String, String>, digest: &str) -> String {
    let column = |ids: &[String]| -> String {
        if ids.is_empty() {
            return "**■ 시험 없음**".to_string();
        }
        let n = |st: &str| ids.iter().filter(|c| claim_state.get(*c).map(String::as_str) == Some(st)).count();
        let (passed, failed, not_run) = (n("passed"), n("failed"), n("not_run"));
        let mut parts = vec![format!("주장 {}: 통과 {passed}", ids.len())];
        if failed > 0 {
            parts.push(format!("**실패 {failed}**"));
        }
        if not_run > 0 {
            parts.push(format!("**■ 미실행 {not_run}**"));
        }
        parts.join(" · ")
    };
    let mut md = format!(
        "# 요구사항별 확인 현황(R01~R15)\n\n\
         > 자동 생성 문서다. 고치려면 `registry/requirements.toml`이나 `registry/claims.toml`을 고치고 `cargo run -p xtask -- docs`를 실행한다.\n\
         > 결과는 현재 소스(다이제스트 `{digest}`)에서 돌린 것만 센다. 다른 소스에서 돌린 결과는 **미실행**으로 센다.\n\n\
         - 로직(코어+가짜): 코어와 가짜 거래소·시뮬레이션·loopback 가짜 Bybit로 확인한다. 장애 주입과 강제 종료는 여기서만 원할 때 재현할 수 있다.\n\
         - 실제 Bybit: 테스트넷에 실제로 보낸 시험(`{BYBIT_SUITE}` 묶음)만 센다. 어떤 가짜도 이 칸에 들어가지 않는다.\n\
         - **■ 미실행**: 시험은 있는데 현재 소스에서 돌린 결과가 없다. **■ 시험 없음**: 이 칸을 확인하는 주장이 없다.\n\n\
         | R | 요구 | 로직(코어+가짜) | 실제 Bybit |\n|---|---|---|---|\n"
    );
    for r in requirements {
        md += &format!("| {} | {} | {} | {} |\n", s(r, "id"), cell(s(r, "text")), column(&list(r, "logic")), column(&list(r, "bybit")));
    }
    md += "\n";
    for r in requirements {
        md += &format!(
            "## {} — {}\n\n- 출처: {}\n- 판정 경계: {}\n- 로직(코어+가짜): {}\n- 실제 Bybit: {}\n- 확인하지 않은 범위: {}\n",
            s(r, "id"),
            s(r, "text"),
            s(r, "source"),
            s(r, "boundary"),
            column(&list(r, "logic")),
            column(&list(r, "bybit")),
            s(r, "gap"),
        );
        let untested = list(r, "untested");
        if !untested.is_empty() {
            md += "- 시험이 없는 규칙:\n";
            for u in &untested {
                md += &format!("  - {u}\n");
            }
        }
        let ids: Vec<String> = list(r, "logic").into_iter().chain(list(r, "bybit")).collect();
        if !ids.is_empty() {
            md += "\n| 주장 | 칸 | 상태 | 주장 내용 |\n|---|---|---|---|\n";
            for c in &ids {
                let col = if list(r, "bybit").contains(c) { "실제 Bybit" } else { "로직" };
                let statement = claims_out.iter().find(|x| s(x, "id") == c).map(|x| s(x, "statement")).unwrap_or("");
                let st = ko_status(claim_state.get(c).map(String::as_str).unwrap_or(""));
                let st = if st == "미실행" { "**■ 미실행**".to_string() } else { st.to_string() };
                md += &format!("| [{c}](../../registry/claims.toml) | {col} | {st} | {} |\n", cell(statement));
            }
        }
        md += "\n";
    }
    md
}

#[cfg(test)]
mod tests {
    use super::*;

    /// This repository with one line of a registry file changed: links to
    /// everything else. The answer of `xtask registry` for it.
    fn check_with(case: &str, file: &str, from: &str, to: &str) -> i32 {
        let real = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().expect("the root");
        let root = std::env::temp_dir().join(format!("xtask-registry-{}-{case}", std::process::id()));
        std::fs::create_dir_all(root.join("registry")).expect("a new folder");
        for e in std::fs::read_dir(&real).expect("the root").flatten().filter(|e| e.file_name() != "registry") {
            std::os::unix::fs::symlink(e.path(), root.join(e.file_name())).expect("a link");
        }
        for e in std::fs::read_dir(real.join("registry")).expect("the registry").flatten() {
            std::fs::copy(e.path(), root.join("registry").join(e.file_name())).expect("a copy");
        }
        let path = root.join("registry").join(file);
        let text = std::fs::read_to_string(&path).expect("the file");
        assert!(text.contains(from), "{file} has no {from}");
        std::fs::write(&path, text.replacen(from, to, 1)).expect("the change");
        let code = run(&root, false);
        std::fs::remove_dir_all(&root).expect("the folder goes");
        code
    }

    #[test]
    fn the_registry_check_fails_on_planted_faults() {
        assert_eq!(check_with("clean", "claims.toml", "V-NEW-1", "V-NEW-1"), 0);
        for (case, file, from, to) in [
            ("test", "claims.toml", "tests = [\"", "tests = [\"core/no_such_test\", \""),
            ("claim", "claims.toml", "id = \"V-NEW-1\"", "id = \"V-NEW-0\""),
            ("event", "contracts.toml", "events = [\"", "events = [\"no_such_event\", \""),
            ("adr", "decisions.toml", "id = \"ADR-004\"", "id = \"ADR-904\""),
        ] {
            assert_eq!(check_with(case, file, from, to), 1, "{case}");
        }
    }
}
