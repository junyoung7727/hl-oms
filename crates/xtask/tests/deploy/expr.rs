//! The expression scanner (ADR-035 D7): the metric names, label names,
//! label matchers and functions of a MetricsQL expression, for the subset
//! the rule files use. It is not a parser: `vmalert -dryRun` checks the
//! syntax where the binary exists.

/// Functions the rule files may use (rule R4). `label_values` is Grafana
/// templating only; `bottomk` is used by dashboard tables (G11);
/// `quantile_over_time` by the baselines (ADR-046).
pub const FUNCTIONS: &[&str] = &[
    "time",
    "vector",
    "absent",
    "absent_over_time",
    "last_over_time",
    "tfirst_over_time",
    "tlast_over_time",
    "max_over_time",
    "min_over_time",
    "avg_over_time",
    "sum_over_time",
    "count_over_time",
    "quantile_over_time",
    "increase",
    "resets",
    "rate",
    "deriv",
    "clamp_min",
    "abs",
    "round",
    "max",
    "min",
    "sum",
    "count",
    "avg",
    "topk",
    "bottomk",
    "label_values",
];

/// Keywords followed by a parenthesised label list. Tested before the
/// function rule, so `on(venue)` is a label list, not a function.
const LIST_KEYWORDS: &[&str] = &[
    "by",
    "without",
    "on",
    "ignoring",
    "group_left",
    "group_right",
];
/// Of these, the ones whose list may be left out.
const LIST_OPTIONAL: &[&str] = &["group_left", "group_right"];
/// Keywords that are neither names nor functions.
const SKIP_KEYWORDS: &[&str] = &["and", "or", "unless", "bool", "offset"];

/// `(label, operator, value)` of a matcher inside `{…}`.
pub type Matcher = (String, String, String);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Scan {
    pub names: Vec<String>,
    pub labels: Vec<String>,
    /// `(label, operator, value)` of every matcher inside `{…}`.
    pub matchers: Vec<(String, String, String)>,
    pub functions: Vec<String>,
    /// Shapes the scanner does not read (rule R4).
    pub errors: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Tok {
    Ident(String),
    Str(String),
    /// A number or a duration (`60`, `0.9`, `26h`, `1e3`).
    Num,
    /// A Grafana variable (`$venue`, `${venue}`, `$__interval`).
    Var,
    Open(char),
    Close(char),
    Op(String),
}

fn ident_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_' || c == ':'
}

fn ident_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == ':'
}

fn tokens(expr: &str, errors: &mut Vec<String>) -> Vec<Tok> {
    let c: Vec<char> = expr.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < c.len() {
        let ch = c[i];
        if ch.is_whitespace() {
            i += 1;
        } else if ch == '"' || ch == '\'' || ch == '`' {
            let mut s = String::new();
            let mut j = i + 1;
            let mut closed = false;
            while j < c.len() {
                if c[j] == '\\' && ch != '`' && j + 1 < c.len() {
                    s.push(c[j + 1]);
                    j += 2;
                } else if c[j] == ch {
                    closed = true;
                    j += 1;
                    break;
                } else {
                    s.push(c[j]);
                    j += 1;
                }
            }
            if !closed {
                errors.push("a string literal is not closed".to_string());
            }
            out.push(Tok::Str(s));
            i = j;
        } else if ch.is_ascii_digit()
            || (ch == '.' && c.get(i + 1).is_some_and(|d| d.is_ascii_digit()))
        {
            while i < c.len() && (c[i].is_ascii_alphanumeric() || c[i] == '.' || c[i] == '_') {
                i += 1;
            }
            out.push(Tok::Num);
        } else if ch == '$' {
            i += 1;
            if c.get(i) == Some(&'{') {
                while i < c.len() && c[i] != '}' {
                    i += 1;
                }
                i += 1;
            } else {
                while i < c.len() && ident_char(c[i]) {
                    i += 1;
                }
            }
            out.push(Tok::Var);
        } else if ident_start(ch) {
            let start = i;
            while i < c.len() && ident_char(c[i]) {
                i += 1;
            }
            out.push(Tok::Ident(c[start..i].iter().collect()));
        } else if "({[".contains(ch) {
            out.push(Tok::Open(ch));
            i += 1;
        } else if ")}]".contains(ch) {
            out.push(Tok::Close(ch));
            i += 1;
        } else {
            let two: String = c[i..(i + 2).min(c.len())].iter().collect();
            if ["=~", "!~", "!=", "==", ">=", "<="].contains(&two.as_str()) {
                out.push(Tok::Op(two));
                i += 2;
            } else {
                out.push(Tok::Op(ch.to_string()));
                i += 1;
            }
        }
    }
    out
}

/// The index of the token that closes the bracket opened at `open`.
fn closing(t: &[Tok], open: usize) -> Option<usize> {
    let Tok::Open(o) = t[open] else { return None };
    let close = match o {
        '(' => ')',
        '[' => ']',
        _ => '}',
    };
    let mut depth = 0usize;
    for (j, tok) in t.iter().enumerate().skip(open) {
        match tok {
            Tok::Open(x) if *x == o => depth += 1,
            Tok::Close(x) if *x == close => {
                depth -= 1;
                if depth == 0 {
                    return Some(j);
                }
            }
            _ => {}
        }
    }
    None
}

pub fn scan(expr: &str) -> Scan {
    let mut s = Scan::default();
    let t = tokens(expr, &mut s.errors);
    let mut i = 0;
    while i < t.len() {
        match &t[i] {
            Tok::Ident(w) if LIST_KEYWORDS.contains(&w.as_str()) => {
                if t.get(i + 1) == Some(&Tok::Open('(')) {
                    i = label_list(&t, i + 1, &mut s);
                    continue;
                }
                if !LIST_OPTIONAL.contains(&w.as_str()) {
                    s.errors.push(format!("{w} without a label list"));
                }
            }
            Tok::Ident(w) if SKIP_KEYWORDS.contains(&w.as_str()) => {}
            Tok::Ident(w) => match t.get(i + 1) {
                Some(Tok::Open('(')) => s.functions.push(w.clone()),
                Some(Tok::Ident(k)) if k == "by" || k == "without" => {
                    // The prefix form `f by (labels) (…)`.
                    let list_then_args = t.get(i + 2) == Some(&Tok::Open('('))
                        && closing(&t, i + 2)
                            .is_some_and(|c| t.get(c + 1) == Some(&Tok::Open('(')));
                    if list_then_args {
                        s.functions.push(w.clone());
                    } else {
                        s.errors.push(format!(
                            "{w} {k}: not an aggregate of the form `f {k} (labels) (…)`"
                        ));
                    }
                }
                _ => s.names.push(w.clone()),
            },
            Tok::Open('{') => {
                i = matchers(&t, i + 1, &mut s);
                continue;
            }
            Tok::Open('[') => match closing(&t, i) {
                Some(c) => {
                    i = c + 1;
                    continue;
                }
                None => s.errors.push("a [ is not closed".to_string()),
            },
            _ => {}
        }
        i += 1;
    }
    s
}

/// Reads `(a, b, …)` starting at the `(` at `open`; returns the index after
/// the `)`.
fn label_list(t: &[Tok], open: usize, s: &mut Scan) -> usize {
    let mut i = open + 1;
    while i < t.len() {
        match &t[i] {
            Tok::Close(')') => return i + 1,
            Tok::Ident(l) => s.labels.push(l.clone()),
            Tok::Op(o) if o == "," => {}
            other => s.errors.push(format!("{other:?} in a label list")),
        }
        i += 1;
    }
    s.errors.push("a label list is not closed".to_string());
    i
}

/// Reads `label op "value", …}` starting after a `{`; returns the index
/// after the `}`.
fn matchers(t: &[Tok], mut i: usize, s: &mut Scan) -> usize {
    while i < t.len() {
        match (&t[i], t.get(i + 1), t.get(i + 2)) {
            (Tok::Close('}'), _, _) => return i + 1,
            (Tok::Op(o), _, _) if o == "," => i += 1,
            (Tok::Ident(l), Some(Tok::Op(op)), Some(Tok::Str(v)))
                if ["=", "!=", "=~", "!~"].contains(&op.as_str()) =>
            {
                s.labels.push(l.clone());
                s.matchers.push((l.clone(), op.clone(), v.clone()));
                i += 3;
            }
            (other, _, _) => {
                s.errors.push(format!("{other:?} in a label matcher"));
                i += 1;
            }
        }
    }
    s.errors.push("a { is not closed".to_string());
    i
}

/// The function of `expr` when the whole expression is one call `f(…)`.
pub fn outer_call(expr: &str) -> Option<String> {
    let t = tokens(expr, &mut Vec::new());
    match (&t.first()?, t.get(1)) {
        (Tok::Ident(f), Some(Tok::Open('('))) if closing(&t, 1) == Some(t.len() - 1) => {
            Some(f.clone())
        }
        _ => None,
    }
}

/// Aggregations whose result keeps only the labels of their `by` list,
/// every label but those of their `without` list, or none without a list.
const AGGREGATES: &[&str] = &["sum", "max", "min", "count", "avg"];

/// The labels of the list whose `(` is at `open`, and the index of its `)`.
fn list_at(t: &[Tok], open: usize) -> Option<(Vec<&str>, usize)> {
    let close = closing(t, open)?;
    let labels = t[open + 1..close]
        .iter()
        .filter_map(|x| match x {
            Tok::Ident(l) => Some(l.as_str()),
            _ => None,
        })
        .collect();
    Some((labels, close))
}

/// Whether an aggregation with this grouping drops `label`.
fn drops(grouping: Option<(&str, Vec<&str>)>, label: &str) -> bool {
    match grouping {
        None => true,
        Some(("without", l)) => l.contains(&label),
        Some((_, l)) => !l.contains(&label),
    }
}

/// The argument spans `(open, close)` of the aggregations that drop `label`.
fn dropping_spans(t: &[Tok], label: &str) -> Vec<(usize, usize)> {
    fn grouping_kw(x: Option<&Tok>) -> Option<&str> {
        match x {
            Some(Tok::Ident(k)) if k == "by" || k == "without" => Some(k.as_str()),
            _ => None,
        }
    }
    let mut spans = Vec::new();
    for i in 0..t.len() {
        let Tok::Ident(f) = &t[i] else { continue };
        if !AGGREGATES.contains(&f.as_str()) {
            continue;
        }
        if t.get(i + 1) == Some(&Tok::Open('(')) {
            // `f (…)` or `f (…) by (…)`.
            let Some(close) = closing(t, i + 1) else { continue };
            let grouping = grouping_kw(t.get(close + 1))
                .filter(|_| t.get(close + 2) == Some(&Tok::Open('(')))
                .and_then(|k| Some((k, list_at(t, close + 2)?.0)));
            if drops(grouping, label) {
                spans.push((i + 1, close));
            }
        } else if let Some(k) = grouping_kw(t.get(i + 1)) {
            // `f by (…) (…)`.
            if t.get(i + 2) != Some(&Tok::Open('(')) {
                continue;
            }
            let Some((labels, list_close)) = list_at(t, i + 2) else { continue };
            if t.get(list_close + 1) != Some(&Tok::Open('(')) {
                continue;
            }
            let Some(close) = closing(t, list_close + 1) else { continue };
            if drops(Some((k, labels)), label) {
                spans.push((list_close + 1, close));
            }
        }
    }
    spans
}

/// The metric selectors of `expr` whose series keep `label`, each with its
/// matchers: those not inside an aggregation that drops it (`f by (…) (…)`
/// or `f (…) by (…)` without `label` in the list, `f without (…) (…)` with
/// it, `f (…)` with no list). `topk` and other functions keep every label;
/// each side of a binary operation is read on its own.
pub fn keeping(expr: &str, label: &str) -> Vec<(String, Vec<Matcher>)> {
    let t = tokens(expr, &mut Vec::new());
    let spans = dropping_spans(&t, label);
    outside(&t, &spans)
}

/// Every metric selector of `expr` with its matchers.
pub fn selectors(expr: &str) -> Vec<(String, Vec<Matcher>)> {
    outside(&tokens(expr, &mut Vec::new()), &[])
}

fn outside(t: &[Tok], spans: &[(usize, usize)]) -> Vec<(String, Vec<Matcher>)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < t.len() {
        match &t[i] {
            Tok::Ident(w) if LIST_KEYWORDS.contains(&w.as_str()) => {
                if t.get(i + 1) == Some(&Tok::Open('(')) {
                    i = closing(t, i + 1).map_or(t.len(), |c| c + 1);
                    continue;
                }
            }
            Tok::Ident(w) if SKIP_KEYWORDS.contains(&w.as_str()) => {}
            Tok::Ident(w) => {
                let function = matches!(t.get(i + 1), Some(Tok::Open('(')))
                    || matches!(t.get(i + 1), Some(Tok::Ident(k)) if k == "by" || k == "without");
                if !function {
                    let mut s = Scan::default();
                    let next = if t.get(i + 1) == Some(&Tok::Open('{')) {
                        matchers(t, i + 2, &mut s)
                    } else {
                        i + 1
                    };
                    if !spans.iter().any(|&(a, b)| a < i && i < b) {
                        out.push((w.clone(), s.matchers));
                    }
                    i = next;
                    continue;
                }
            }
            Tok::Open('{') => {
                i = matchers(t, i + 1, &mut Scan::default());
                continue;
            }
            Tok::Open('[') => {
                i = closing(t, i).map_or(t.len(), |c| c + 1);
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    out
}

/// The text inside each `{{ … }}` of a vmalert template; `None` when one is
/// not closed. A `}}` inside a string does not close it.
fn actions(text: &str) -> Option<Vec<&str>> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some((_, after)) = rest.split_once("{{") {
        let mut quote = None;
        let mut escaped = false;
        let end = after.char_indices().find_map(|(i, c)| {
            match quote {
                _ if escaped => escaped = false,
                Some(q) if c == q => quote = None,
                Some(q) => escaped = c == '\\' && q != '`',
                None if "\"'`".contains(c) => quote = Some(c),
                None if after[i..].starts_with("}}") => return Some(i),
                None => {}
            }
            None
        })?;
        out.push(&after[..end]);
        rest = &after[end + 2..];
    }
    Some(out)
}

/// The MetricsQL of every `query "…"` of a vmalert annotation template, and
/// the calls that cannot be read: a `query` whose argument is not a string
/// literal right after it (rule R4).
pub fn template_queries(text: &str) -> (Vec<String>, Vec<String>) {
    let (mut queries, mut errors) = (Vec::new(), Vec::new());
    let Some(actions) = actions(text) else {
        return (queries, vec!["a {{ is not closed".to_string()]);
    };
    for a in actions {
        let t = tokens(a, &mut errors);
        for (i, tok) in t.iter().enumerate() {
            let field = i > 0 && t[i - 1] == Tok::Op(".".to_string());
            if *tok != Tok::Ident("query".to_string()) || field {
                continue;
            }
            match t.get(i + 1) {
                Some(Tok::Str(q)) => queries.push(q.clone()),
                _ => errors.push("the argument of query must be a string literal".to_string()),
            }
        }
    }
    (queries, errors)
}

/// (expr, names, labels, functions, error count).
type Case = (
    &'static str,
    &'static [&'static str],
    &'static [&'static str],
    &'static [&'static str],
    usize,
);

#[test]
fn the_scanner_finds_names_labels_and_functions() {
    fn v(x: &[&str]) -> Vec<String> {
        x.iter().map(ToString::to_string).collect()
    }
    let cases: &[Case] = &[
        (
            "time() - max by (venue) (md_collector_heartbeat_ts{venue=\"bybit\"}) > 60 or absent_over_time(md_collector_heartbeat_ts{venue=\"bybit\"}[2m])",
            &["md_collector_heartbeat_ts", "md_collector_heartbeat_ts"],
            &["venue", "venue", "venue"],
            &["time", "max", "absent_over_time"],
            0,
        ),
        ("max by (venue) (m)", &["m"], &["venue"], &["max"], 0),
        ("sum(m) by (a, b)", &["m"], &["a", "b"], &["sum"], 0),
        ("x and on(venue) y", &["x", "y"], &["venue"], &[], 0),
        (
            "x * on(a) group_left(b) y",
            &["x", "y"],
            &["a", "b"],
            &[],
            0,
        ),
        ("x * on(a) group_left y", &["x", "y"], &["a"], &[], 0),
        ("m by (venue)", &[], &["venue"], &[], 1),
        ("m by", &[], &[], &[], 2),
        ("x and on y", &["x", "y"], &[], &[], 1),
        ("x[30d] offset 26h", &["x"], &[], &[], 0),
        (
            "last_over_time(x[26h]) - (last_over_time(x[30d] offset 26h) or last_over_time(x[26h]) * 0) > 0",
            &["x", "x", "x"],
            &[],
            &["last_over_time", "last_over_time", "last_over_time"],
            0,
        ),
        (
            "sum_over_time(md_msgs{venue=~\"$venue\"}[$__interval]) / ${step}",
            &["md_msgs"],
            &["venue"],
            &["sum_over_time"],
            0,
        ),
        (
            "process_resident_memory_bytes{job=\"vm\", instance!~'a.*'} > 0.9 * 1073741824 + 1e3",
            &["process_resident_memory_bytes"],
            &["job", "instance"],
            &[],
            0,
        ),
        ("x{a=\"b\\\"c\"} == bool 1", &["x"], &["a"], &[], 0),
        ("x{a=\"b}", &["x"], &["a"], &[], 2),
        ("x{a}", &["x"], &[], &[], 1),
        ("nosuch_fn(x) unless y", &["x", "y"], &[], &["nosuch_fn"], 0),
        ("vector(1)", &[], &[], &["vector"], 0),
    ];
    for &(expr, names, labels, functions, errors) in cases {
        let s = scan(expr);
        assert_eq!(s.names, v(names), "names of {expr}");
        assert_eq!(s.labels, v(labels), "labels of {expr}");
        assert_eq!(s.functions, v(functions), "functions of {expr}");
        assert_eq!(s.errors.len(), errors, "errors of {expr}: {:?}", s.errors);
    }
    let s = scan("up{job=~\"a|b\", x!=\"\"} == 0");
    assert_eq!(
        s.matchers,
        vec![
            ("job".to_string(), "=~".to_string(), "a|b".to_string()),
            ("x".to_string(), "!=".to_string(), String::new()),
        ]
    );
}

#[test]
fn the_selectors_that_keep_a_label_are_those_outside_an_aggregation_dropping_it() {
    fn names(e: &str) -> Vec<String> {
        keeping(e, "symbol").into_iter().map(|(n, _)| n).collect()
    }
    let none: &[&str] = &[];
    let cases: &[(&str, &[&str])] = &[
        // Dropped: a `by` list without the label in either form, a `without`
        // list with it, no list, or an outer aggregation that drops it.
        (
            "sum by (market) (sum_over_time(md_msgs{venue=~\"$venue\"}[1m])) / 60",
            none,
        ),
        ("sum(x) by (venue, market)", none),
        ("sum without (symbol) (x)", none),
        ("count(x > 60) / count(x)", none),
        ("sum by (venue) (max by (symbol) (x))", none),
        (
            "count by (venue, market, channel) (x{channel=~\"orderbook.*\"} > 60) / count by (venue, market, channel) (x)",
            none,
        ),
        // Kept: the label in the `by` list, another label in `without`, a
        // function that is no aggregation, `topk`, no aggregation at all.
        ("max by (market, symbol) (x)", &["x"]),
        ("sum(x) by (symbol)", &["x"]),
        ("sum without (side) (x)", &["x"]),
        ("rate(x[5m])", &["x"]),
        ("topk(20, max by (market, symbol) (x))", &["x"]),
        ("x", &["x"]),
        // Each side of a binary operation on its own.
        ("sum by (market) (x) * on(market) group_left y", &["y"]),
        (
            "x{levels=\"10\"} * on(venue, market, symbol, channel) group_left y",
            &["x", "y"],
        ),
        ("max by (venue) (x) or z", &["z"]),
    ];
    for &(e, want) in cases {
        assert_eq!(names(e), want, "{e}");
    }
    // The whole expression as one call, or not.
    assert_eq!(outer_call("topk(20, max by (a) (x))").as_deref(), Some("topk"));
    assert_eq!(outer_call(" bottomk (20, x) ").as_deref(), Some("bottomk"));
    assert_eq!(outer_call("topk(20, x) or y"), None);
    assert_eq!(outer_call("x"), None);
    // Each kept selector comes with its own matchers.
    assert_eq!(
        keeping(
            "x{venue=~\"$venue\", symbol=~\"$symbol\"} / y{symbol=\"A\"}",
            "symbol"
        ),
        vec![
            (
                "x".to_string(),
                vec![
                    ("venue".to_string(), "=~".to_string(), "$venue".to_string()),
                    ("symbol".to_string(), "=~".to_string(), "$symbol".to_string()),
                ]
            ),
            (
                "y".to_string(),
                vec![("symbol".to_string(), "=".to_string(), "A".to_string())]
            ),
        ]
    );
}

#[test]
fn the_queries_of_a_template_are_the_literals_after_query() {
    let cases: &[(&str, &[&str], usize)] = &[
        ("no template, only the word query \"x\"", &[], 0),
        ("{{ $value }} and query \"x\" outside", &[], 0),
        ("{{ query \"up == 0\" | first | value }}", &["up == 0"], 0),
        ("{{query `up{job='a'}`}}", &["up{job='a'}"], 0),
        (
            "{{ with query \"a{b=\\\"c\\\"}\" }}{{ . | first }}{{ else if query `d` }}x{{ end }}",
            &["a{b=\"c\"}", "d"],
            0,
        ),
        ("{{ $q := (query `a`) }}{{ if and (query `b`) $q }}y{{ end }}", &["a", "b"], 0),
        // `}}` inside a string does not end the action.
        ("{{ printf `}}` }}{{ query \"x}}\" }}", &["x}}"], 0),
        // Not a call: a string, a variable, a field, another function.
        ("{{ `query` }}{{ $query }}{{ .query }}{{ queryEscape `x` }}", &[], 0),
        // A query that is not a literal cannot be checked.
        ("{{ query $q }}", &[], 1),
        ("{{ `up` | query }}", &[], 1),
        ("{{ query (printf `up{job='%s'}` $labels.job) }}", &[], 1),
        ("{{ query `a` }}{{ query }}", &["a"], 1),
        // An action that is not closed.
        ("{{ query `a`", &[], 1),
        ("{{ query \"a }}", &[], 1),
    ];
    for &(text, queries, errors) in cases {
        let (q, e) = template_queries(text);
        assert_eq!(q, queries, "queries of {text}");
        assert_eq!(e.len(), errors, "errors of {text}: {e:?}");
    }
}
