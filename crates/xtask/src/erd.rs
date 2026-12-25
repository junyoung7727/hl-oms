//! The entity relationship diagram that `xtask docs` generates from the lake
//! contract (`contracts/lake`): an interactive page, and a picture of the key
//! columns for the design document. Columns come from the contract files;
//! the contract states its joins in prose, so they are written here, and the
//! tests hold every joined column to the contract. CI fails when the
//! committed files differ.

use std::fmt::Write as _;

use serde_json::Value;

const PAGE: &str = "docs/generated/lake-erd.html";
const PICTURE: &str = "docs/generated/lake-erd.svg";

pub fn files() -> Vec<(&'static str, String)> {
    let tables = tables();
    let page = include_str!("erd.html")
        .replace("{{all}}", &draw(&tables, false, "all"))
        .replace("{{keys}}", &draw(&tables, true, "keys"))
        .replace("{{joins}}", &joins());
    vec![
        (PAGE, page),
        (PICTURE, format!("{}\n", draw(&tables, true, "keys"))),
    ]
}

struct Column {
    name: String,
    ty: String,
    nullable: bool,
    key: bool,
    note: String,
}

struct Table {
    name: &'static str,
    /// The contract's one-line description.
    note: String,
    layer: &'static str,
    colour: &'static str,
    icon: &'static str,
    /// Column of the picture, from the left.
    at: usize,
    columns: Vec<Column>,
}

/// Name, contract, layer, icon, column of the picture. Tables of one column
/// stand in this order from the top.
const TABLES: [(&str, &str, &str, &str, usize); 9] = [
    (
        "instrument",
        include_str!("../../../contracts/lake/l1/instrument.table.json"),
        LAKE,
        "coins",
        0,
    ),
    (
        "gap",
        include_str!("../../../contracts/lake/l1/gap.table.json"),
        LAKE,
        "gap",
        0,
    ),
    (
        "trade",
        include_str!("../../../contracts/lake/l1/trade.table.json"),
        LAKE,
        "swap",
        1,
    ),
    (
        "book_msg",
        include_str!("../../../contracts/lake/l1/book_msg.table.json"),
        LAKE,
        "layers",
        1,
    ),
    (
        "ticker",
        include_str!("../../../contracts/lake/l1/ticker.table.json"),
        LAKE,
        "activity",
        1,
    ),
    (
        "raw_file",
        include_str!("../../../contracts/lake/xrepo/manifest_line.schema.json"),
        RAW,
        "file",
        2,
    ),
    (
        "orders",
        include_str!("../../../contracts/lake/trading/orders.table.json"),
        TRADING,
        "cart",
        2,
    ),
    (
        "fills",
        include_str!("../../../contracts/lake/trading/fills.table.json"),
        TRADING,
        "receipt",
        3,
    ),
    (
        "events",
        include_str!("../../../contracts/lake/trading/events.table.json"),
        TRADING,
        "scroll",
        3,
    ),
];
const RAW: &str = "raw_data";
const LAKE: &str = "lake_house";
const TRADING: &str = "trading";

fn colour(layer: &str) -> &'static str {
    match layer {
        RAW => "#4b5563",
        TRADING => "#0f766e",
        _ => "#1d4ed8",
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// Equal values pick the row.
    Equal,
    /// Equal names, and a time decides which row.
    Time,
}

struct Join {
    from: &'static str,
    to: &'static str,
    /// Pairs of columns; the line runs between the first pair.
    on: &'static [(&'static str, &'static str)],
    kind: Kind,
    /// How many rows of `from` and of `to` meet: "N:1", "1:1", "N:N".
    many: &'static str,
    note: &'static str,
}

const RAW_FILE: &[(&str, &str)] = &[("l0_file_id", "l0_file_id")];
const SYMBOL: &[(&str, &str)] = &[
    ("symbol", "symbol"),
    ("market", "market"),
    ("venue", "venue"),
];
const TOPIC: &[(&str, &str)] = &[
    ("channel", "channel"),
    ("symbol", "symbol"),
    ("market", "market"),
    ("venue", "venue"),
];
const FROM_RAW: &str = "이 행이 나온 원본 파일. rec_no가 그 안의 번호";
const UNITS: &str = "recv_ns 이전의 가장 가까운 종목 정보";
const MISSING: &str = "recv_ns가 빈 구간에 들면 분석에서 뺀다";

const fn join(
    from: &'static str,
    to: &'static str,
    on: &'static [(&'static str, &'static str)],
    kind: Kind,
    many: &'static str,
    note: &'static str,
) -> Join {
    Join {
        from,
        to,
        on,
        kind,
        many,
        note,
    }
}

const JOINS: [Join; 14] = [
    join("trade", "raw_file", RAW_FILE, Kind::Equal, "N:1", FROM_RAW),
    join(
        "book_msg",
        "raw_file",
        RAW_FILE,
        Kind::Equal,
        "N:1",
        FROM_RAW,
    ),
    join("ticker", "raw_file", RAW_FILE, Kind::Equal, "N:1", FROM_RAW),
    join(
        "instrument",
        "raw_file",
        RAW_FILE,
        Kind::Equal,
        "N:1",
        FROM_RAW,
    ),
    join(
        "gap",
        "raw_file",
        RAW_FILE,
        Kind::Equal,
        "N:1",
        "빈 구간의 근거가 된 원본 파일. 없을 수 있다",
    ),
    join("trade", "instrument", SYMBOL, Kind::Time, "N:1", UNITS),
    join("book_msg", "instrument", SYMBOL, Kind::Time, "N:1", UNITS),
    join("ticker", "instrument", SYMBOL, Kind::Time, "N:1", UNITS),
    join("trade", "gap", TOPIC, Kind::Time, "N:N", MISSING),
    join("book_msg", "gap", TOPIC, Kind::Time, "N:N", MISSING),
    join("ticker", "gap", TOPIC, Kind::Time, "N:N", MISSING),
    join(
        "orders",
        "book_msg",
        &[
            ("market_ref_update_id", "update_id"),
            ("market_ref_venue_ts_ns", "venue_ts_ns"),
            ("market_ref_channel", "channel"),
            ("market_ref_symbol", "symbol"),
            ("market_ref_market", "market"),
            ("market_ref_venue", "venue"),
        ],
        Kind::Equal,
        "N:1",
        "주문을 낼 때 보던 호가. 여러 행이 맞으면 변경 행, 먼저 받은 행 순으로 하나",
    ),
    join(
        "fills",
        "orders",
        &[("order_id", "order_id")],
        Kind::Equal,
        "N:1",
        "이 체결의 주문",
    ),
    join(
        "events",
        "orders",
        &[("order_id", "order_id")],
        Kind::Equal,
        "N:1",
        "이 사건의 주문. 없을 수 있다",
    ),
];

fn text(v: &Value, k: &str) -> String {
    v[k].as_str().unwrap_or_default().to_string()
}

/// The columns of a table contract, or of the manifest's JSON Schema.
fn columns(contract: &Value) -> Vec<Column> {
    let none = Vec::new();
    let list = |v: &'_ Value| v.as_array().cloned().unwrap_or_default();
    if let Some(columns) = contract["columns"].as_array() {
        let key = list(&contract["key"]);
        return columns
            .iter()
            .map(|c| Column {
                name: text(c, "name"),
                ty: text(c, "type"),
                nullable: c["nullable"] == Value::Bool(true),
                key: key.contains(&c["name"]),
                note: text(c, "description"),
            })
            .collect();
    }
    let line = &contract["oneOf"][0];
    line["required"]
        .as_array()
        .unwrap_or(&none)
        .iter()
        .map(|name| {
            let name = name.as_str().unwrap_or_default();
            let ty = &line["properties"][name]["type"];
            let types = ty.as_array().cloned().unwrap_or_else(|| vec![ty.clone()]);
            let ty = match types[0].as_str() {
                Some("integer") => "int64",
                Some("array") => "list",
                // An enum or a constant has no type of its own.
                _ if name == "contract_ver" => "int64",
                _ => "string",
            };
            Column {
                name: name.to_string(),
                ty: ty.to_string(),
                nullable: types.iter().any(|t| t == "null"),
                key: name == "l0_file_id",
                note: String::new(),
            }
        })
        .collect()
}

fn tables() -> Vec<Table> {
    TABLES
        .iter()
        .map(|&(name, contract, layer, icon, at)| {
            let contract: Value = serde_json::from_str(contract).unwrap_or_default();
            Table {
                name,
                note: text(&contract, "description"),
                layer,
                colour: colour(layer),
                icon,
                at,
                columns: columns(&contract),
            }
        })
        .collect()
}

/// The joins that use a column, by their number.
fn used(table: &str, column: &str) -> Vec<usize> {
    let has = |j: &Join| {
        j.on.iter()
            .any(|(a, b)| (j.from == table && *a == column) || (j.to == table && *b == column))
    };
    (0..JOINS.len()).filter(|i| has(&JOINS[*i])).collect()
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

// Drawing.

const CARD_W: i32 = 330;
const HEAD: i32 = 46;
const ROW: i32 = 26;
const LANE: i32 = 14;
const TOP: i32 = 70;
const SPACE: i32 = 78;
const COLUMNS: usize = 4;

struct Placed<'a> {
    table: &'a Table,
    shown: Vec<&'a Column>,
    x: i32,
    y: i32,
}

impl Placed<'_> {
    fn height(&self) -> i32 {
        HEAD + self.shown.len() as i32 * ROW + 8
    }

    fn row(&self, column: &str) -> i32 {
        let i = self
            .shown
            .iter()
            .position(|c| c.name == column)
            .unwrap_or(0);
        self.y + HEAD + i as i32 * ROW + ROW / 2 + 2
    }
}

/// The gaps between the columns of the picture that a join runs through:
/// between neighbours one, else the first and the last.
fn gutters(a: usize, b: usize) -> (usize, usize) {
    (a.min(b), a.max(b) - 1)
}

fn place<'a>(tables: &'a [Table], keys: bool) -> (Vec<Placed<'a>>, [i32; COLUMNS], i32) {
    let col = |name: &str| tables.iter().find(|t| t.name == name).map_or(0, |t| t.at);
    let mut lanes = [0; COLUMNS];
    for j in &JOINS {
        let (first, last) = gutters(col(j.from), col(j.to));
        lanes[first] += 1;
        if last != first {
            lanes[last] += 1;
        }
    }
    let mut xs = [20; COLUMNS];
    for c in 1..COLUMNS {
        xs[c] = xs[c - 1] + CARD_W + 80 + lanes[c - 1] * LANE;
    }
    let mut placed: Vec<Placed> = tables
        .iter()
        .map(|t| Placed {
            table: t,
            shown: t
                .columns
                .iter()
                .filter(|c| !keys || c.key || !used(t.name, &c.name).is_empty())
                .collect(),
            x: xs[t.at],
            y: 0,
        })
        .collect();
    let tall = |c: usize, placed: &[Placed]| {
        let of: Vec<i32> = placed
            .iter()
            .filter(|p| p.table.at == c)
            .map(Placed::height)
            .collect();
        of.iter().sum::<i32>() + SPACE * (of.len() as i32 - 1)
    };
    let most = (0..COLUMNS).map(|c| tall(c, &placed)).max().unwrap_or(0);
    for c in 0..COLUMNS {
        let mut y = TOP + (most - tall(c, &placed)) / 2;
        for p in placed.iter_mut().filter(|p| p.table.at == c) {
            p.y = y;
            y += p.height() + SPACE;
        }
    }
    (placed, xs, TOP + most + 30)
}

/// The path of each join.
fn routes(placed: &[Placed], xs: [i32; COLUMNS]) -> Vec<Vec<(i32, i32)>> {
    let of = |name: &str| placed.iter().find(|p| p.table.name == name);
    // Lanes are dealt from the top so that lines of one gap cross little.
    let mut next = [0; COLUMNS];
    let mut lane = |gutter: usize| {
        let x = xs[gutter] + CARD_W + 40 + next[gutter] * LANE;
        next[gutter] += 1;
        x
    };
    let mut through = 0;
    JOINS
        .iter()
        .map(|j| {
            let (Some(a), Some(b)) = (of(j.from), of(j.to)) else {
                return Vec::new();
            };
            let (ca, cb) = j.on[0];
            let right = a.x < b.x;
            let (x1, x2) = if right {
                (a.x + CARD_W, b.x)
            } else {
                (a.x, b.x + CARD_W)
            };
            let (y1, y2) = (a.row(ca), b.row(cb));
            let (first, last) = gutters(a.table.at, b.table.at);
            let m = lane(first);
            if first == last {
                return vec![(x1, y1), (m, y1), (m, y2), (x2, y2)];
            }
            // Past the tables between: through the space under the first.
            let under = placed.iter().find(|p| p.table.at == first + 1);
            let y = under.map_or(TOP, |p| p.y + p.height()) + 26 + through * 24;
            through += 1;
            let n = lane(last);
            vec![(x1, y1), (m, y1), (m, y), (n, y), (n, y2), (x2, y2)]
        })
        .collect()
}

/// The end of a line at a table: a fork for many rows, a bar for one.
fn end(o: &mut String, x: i32, y: i32, out: i32, many: bool) {
    let _ = if many {
        write!(
            o,
            "<path d=\"M{0},{y}L{x},{1}M{0},{y}L{x},{2}\"/>",
            x + 14 * out,
            y - 7,
            y + 7
        )
    } else {
        write!(o, "<path d=\"M{0},{1}V{2}\"/>", x + 10 * out, y - 7, y + 7)
    };
}

fn icon_of(c: &Column, linked: bool) -> &'static str {
    match c.ty.as_str() {
        _ if c.key => "key",
        _ if linked => "link",
        _ if c.name.ends_with("_ns") || c.name.ends_with("_us") || c.name == "sealed_at" => "clock",
        "string" => "type",
        "bool" => "bool",
        t if t.starts_with("list") => "list",
        _ => "hash",
    }
}

/// Lucide icons (ISC), 24 by 24.
const ICONS: [(&str, &str); 16] = [
    (
        "key",
        "<path d=\"M2.586 17.414A2 2 0 0 0 2 18.828V21a1 1 0 0 0 1 1h3a1 1 0 0 0 1-1v-1a1 1 0 0 1 1-1h1a1 1 0 0 0 1-1v-1a1 1 0 0 1 1-1h.172a2 2 0 0 0 1.414-.586l.814-.814a6.5 6.5 0 1 0-4-4z\"/><circle cx=\"16.5\" cy=\"7.5\" r=\".5\"/>",
    ),
    (
        "link",
        "<path d=\"m11 6 1.5-1.5a5 5 0 0 1 8.415 3.51A5 5 0 0 1 19.5 11.5L18 13\"/><path d=\"m13 18-1.5 1.5a5 5 0 0 1-8.415-3.51A5 5 0 0 1 4.5 12.5L6 11\"/><path d=\"m9 15 6-6\"/>",
    ),
    (
        "clock",
        "<circle cx=\"12\" cy=\"12\" r=\"10\"/><path d=\"M12 6v6l4 2\"/>",
    ),
    ("hash", "<path d=\"M4 9h16M4 15h16M10 3 8 21M16 3l-2 18\"/>"),
    (
        "type",
        "<path d=\"M12 4v16\"/><path d=\"M4 7V5a1 1 0 0 1 1-1h14a1 1 0 0 1 1 1v2\"/><path d=\"M9 20h6\"/>",
    ),
    (
        "list",
        "<path d=\"M3 5h.01M3 12h.01M3 19h.01M8 5h13M8 12h13M8 19h13\"/>",
    ),
    (
        "bool",
        "<circle cx=\"9\" cy=\"12\" r=\"3\"/><rect width=\"20\" height=\"14\" x=\"2\" y=\"5\" rx=\"7\"/>",
    ),
    (
        "coins",
        "<path d=\"M13.744 17.736a6 6 0 1 1-7.48-7.48\"/><path d=\"M15 6h1v4\"/><path d=\"m6.134 14.768.866-.5 2 3.464\"/><circle cx=\"16\" cy=\"8\" r=\"6\"/>",
    ),
    (
        "gap",
        "<path d=\"m2 2 20 20\"/><path d=\"M8.35 2.69A10 10 0 0 1 21.3 15.65\"/><path d=\"M19.08 19.08A10 10 0 1 1 4.92 4.92\"/>",
    ),
    (
        "swap",
        "<path d=\"M8 3 4 7l4 4\"/><path d=\"M4 7h16\"/><path d=\"m16 21 4-4-4-4\"/><path d=\"M20 17H4\"/>",
    ),
    (
        "layers",
        "<path d=\"M12.83 2.18a2 2 0 0 0-1.66 0L2.6 6.08a1 1 0 0 0 0 1.83l8.58 3.91a2 2 0 0 0 1.66 0l8.58-3.9a1 1 0 0 0 0-1.83z\"/><path d=\"M2 12a1 1 0 0 0 .58.91l8.6 3.91a2 2 0 0 0 1.65 0l8.58-3.9A1 1 0 0 0 22 12\"/><path d=\"M2 17a1 1 0 0 0 .58.91l8.6 3.91a2 2 0 0 0 1.65 0l8.58-3.9A1 1 0 0 0 22 17\"/>",
    ),
    (
        "activity",
        "<path d=\"M22 12h-2.48a2 2 0 0 0-1.93 1.46l-2.35 8.36a.25.25 0 0 1-.48 0L9.24 2.18a.25.25 0 0 0-.48 0l-2.35 8.36A2 2 0 0 1 4.49 12H2\"/>",
    ),
    (
        "file",
        "<path d=\"M6 22a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h8a2.4 2.4 0 0 1 1.704.706l3.588 3.588A2.4 2.4 0 0 1 20 8v12a2 2 0 0 1-2 2z\"/><path d=\"M14 2v5a1 1 0 0 0 1 1h5\"/><path d=\"M10 9H8M16 13H8M16 17H8\"/>",
    ),
    (
        "cart",
        "<path d=\"m2.05 2.05 1.099-.028a1 1 0 0 1 1.008.815l2.69 14.347A1 1 0 0 0 7.83 18H18\"/><path d=\"M4.563 5h16.435a1 1 0 0 1 .981 1.204l-1.026 6.226A2 2 0 0 1 18.962 14H6.25\"/><circle cx=\"18\" cy=\"20\" r=\"2\"/><circle cx=\"8\" cy=\"20\" r=\"2\"/>",
    ),
    (
        "receipt",
        "<path d=\"M12 17V7\"/><path d=\"M16 8h-6a2 2 0 0 0 0 4h4a2 2 0 0 1 0 4H8\"/><path d=\"M4 3v18l2-1.3 2 1.3 2-1.3 2 1.3 2-1.3 2 1.3 2-1.3 2 1.3V3l-2 1.3L16 3l-2 1.3L12 3l-2 1.3L8 3 6 4.3z\"/>",
    ),
    (
        "scroll",
        "<path d=\"M15 12h-5\"/><path d=\"M15 8h-5\"/><path d=\"M19 17V5a2 2 0 0 0-2-2H4\"/><path d=\"M8 21h12a2 2 0 0 0 2-2v-1a1 1 0 0 0-1-1H11a1 1 0 0 0-1 1v1a2 2 0 1 1-4 0V5a2 2 0 1 0-4 0v2a1 1 0 0 0 1 1h3\"/>",
    ),
];

/// `id` keeps the ids of two pictures in one page apart.
fn draw(tables: &[Table], keys: bool, id: &str) -> String {
    let (placed, xs, h) = place(tables, keys);
    let w = xs[COLUMNS - 1] + CARD_W + 20;
    let mut o = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" id=\"{id}\" viewBox=\"0 0 {w} {h}\" width=\"{w}\" height=\"{h}\" font-family=\"'Noto Sans','Noto Sans KR','Malgun Gothic',sans-serif\">\n<!-- Generated by xtask docs. Icons: Lucide (ISC). -->\n<defs>"
    );
    for (name, body) in ICONS {
        let _ = write!(
            o,
            "\n<symbol id=\"{id}-{name}\" viewBox=\"0 0 24 24\">{body}</symbol>"
        );
    }
    let _ = write!(
        o,
        "\n</defs>\n<rect width=\"{w}\" height=\"{h}\" fill=\"#f8fafc\"/>"
    );
    for (i, layer) in [RAW, LAKE, TRADING].into_iter().enumerate() {
        let x = 20 + i as i32 * 150;
        let _ = write!(
            o,
            "\n<rect x=\"{x}\" y=\"18\" width=\"18\" height=\"18\" rx=\"4\" fill=\"{}\"/><text x=\"{}\" y=\"33\" font-size=\"17\" fill=\"#111827\">{layer}</text>",
            colour(layer),
            x + 26
        );
    }
    for (i, (dash, name)) in [
        ("", "same value"),
        (" stroke-dasharray=\"7 5\"", "matched by time"),
    ]
    .into_iter()
    .enumerate()
    {
        let x = 500 + i as i32 * 200;
        let _ = write!(
            o,
            "\n<path d=\"M{x},27h44\" stroke=\"#475569\" stroke-width=\"2\"{dash}/><text x=\"{}\" y=\"33\" font-size=\"17\" fill=\"#111827\">{name}</text>",
            x + 54
        );
    }
    for (i, (j, route)) in JOINS.iter().zip(routes(&placed, xs)).enumerate() {
        let points: Vec<String> = route.iter().map(|(x, y)| format!("{x},{y}")).collect();
        let points = points.join(" ");
        let dash = if j.kind == Kind::Time {
            " stroke-dasharray=\"7 5\""
        } else {
            ""
        };
        let _ = write!(
            o,
            "\n<g class=\"join\" data-join=\"{i}\" data-from=\"{}\" data-to=\"{}\" fill=\"none\" stroke=\"#64748b\" stroke-width=\"2\"><polyline class=\"hit\" points=\"{points}\" stroke=\"transparent\" stroke-width=\"12\"/><polyline points=\"{points}\" stroke-linejoin=\"round\"{dash}/>",
            j.from, j.to
        );
        if let (Some(a), Some(b), Some(next), Some(before)) = (
            route.first(),
            route.last(),
            route.get(1),
            route.iter().rev().nth(1),
        ) {
            let (left, right) = j.many.split_once(':').unwrap_or(("N", "1"));
            end(&mut o, a.0, a.1, (next.0 - a.0).signum(), left == "N");
            end(&mut o, b.0, b.1, (before.0 - b.0).signum(), right == "N");
        }
        o.push_str("</g>");
    }
    for p in &placed {
        let (t, x, y) = (p.table, p.x, p.y);
        let _ = write!(
            o,
            "\n<g class=\"table\" data-table=\"{0}\" tabindex=\"0\" role=\"button\" aria-label=\"{0}\"><title>{0}: {1}</title><rect x=\"{x}\" y=\"{y}\" width=\"{CARD_W}\" height=\"{2}\" rx=\"9\" fill=\"#fff\" stroke=\"{3}\" stroke-width=\"1.6\"/><path d=\"M{x},{4}v-{5}a9,9 0 0 1 9,-9h{6}a9,9 0 0 1 9,9v{5}z\" fill=\"{3}\"/><use href=\"#{id}-{7}\" x=\"{8}\" y=\"{9}\" width=\"22\" height=\"22\" fill=\"none\" stroke=\"#fff\" stroke-width=\"2\" stroke-linecap=\"round\" stroke-linejoin=\"round\"/><text x=\"{10}\" y=\"{11}\" font-size=\"19\" font-weight=\"700\" fill=\"#fff\">{0}</text><text x=\"{12}\" y=\"{11}\" font-size=\"14\" fill=\"#fff\" text-anchor=\"end\">{13}</text>",
            t.name,
            escape(&t.note),
            p.height(),
            t.colour,
            y + HEAD - 4,
            HEAD - 4 - 9,
            CARD_W - 18,
            t.icon,
            x + 12,
            y + 10,
            x + 43,
            y + 28,
            x + CARD_W - 12,
            t.layer,
        );
        for c in &p.shown {
            let joins = used(t.name, &c.name);
            let icon = icon_of(c, !joins.is_empty());
            let mid = p.row(&c.name);
            let ink = match icon {
                "key" => "#b45309",
                "link" => "#1d4ed8",
                _ => "#94a3b8",
            };
            let numbers: Vec<String> = joins.iter().map(ToString::to_string).collect();
            let _ = write!(
                o,
                "\n<g class=\"column\" data-column=\"{0}\" data-joins=\"{1}\"><title>{0} {2}{3}{4}</title><rect x=\"{5}\" y=\"{6}\" width=\"{7}\" height=\"{ROW}\" fill=\"#fff\"/><use href=\"#{id}-{icon}\" x=\"{8}\" y=\"{9}\" width=\"15\" height=\"15\" fill=\"none\" stroke=\"{ink}\" stroke-width=\"2.2\" stroke-linecap=\"round\" stroke-linejoin=\"round\"/><text x=\"{10}\" y=\"{11}\" font-size=\"15\" fill=\"#111827\"{12}>{0}</text><text x=\"{13}\" y=\"{11}\" font-size=\"13.5\" fill=\"#64748b\" text-anchor=\"end\">{2}{14}</text></g>",
                escape(&c.name),
                numbers.join(" "),
                escape(&c.ty),
                if c.nullable { ", NULL 가능" } else { "" },
                if c.note.is_empty() {
                    String::new()
                } else {
                    format!(": {}", escape(&c.note))
                },
                x + 2,
                mid - ROW / 2,
                CARD_W - 4,
                x + 14,
                mid - 7,
                x + 38,
                mid + 5,
                if c.key { " font-weight=\"700\"" } else { "" },
                x + CARD_W - 12,
                if c.nullable { "?" } else { "" },
            );
        }
        o.push_str("</g>");
    }
    o.push_str("\n</svg>");
    o
}

/// What the page writes about a join.
fn joins() -> String {
    let list: Vec<Value> = JOINS
        .iter()
        .map(|j| {
            serde_json::json!({
                "from": j.from, "to": j.to, "many": j.many, "note": j.note,
                "on": j.on.iter().map(|(a, b)| [a, b]).collect::<Vec<_>>(),
            })
        })
        .collect();
    serde_json::to_string_pretty(&list).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_table_has_the_columns_of_its_contract_and_a_key() {
        for t in tables() {
            assert!(t.columns.len() >= 9, "{}", t.name);
            assert!(t.columns.iter().any(|c| c.key), "{}", t.name);
            assert!(
                t.columns
                    .iter()
                    .all(|c| !c.name.is_empty() && !c.ty.is_empty()),
                "{}",
                t.name
            );
        }
    }

    #[test]
    fn joins_name_columns_of_the_contract_with_one_type() {
        let tables = tables();
        let ty = |table: &str, column: &str| {
            let t = tables
                .iter()
                .find(|t| t.name == table)
                .expect("a table of the picture");
            let c = t.columns.iter().find(|c| c.name == column);
            c.unwrap_or_else(|| panic!("{table}.{column}")).ty.clone()
        };
        for j in &JOINS {
            for (a, b) in j.on {
                assert_eq!(ty(j.from, a), ty(j.to, b), "{}.{a} {}.{b}", j.from, j.to);
            }
        }
    }

    #[test]
    fn every_table_is_joined() {
        for t in tables() {
            assert!(
                JOINS.iter().any(|j| j.from == t.name || j.to == t.name),
                "{}",
                t.name
            );
        }
    }

    #[test]
    fn lines_do_not_run_through_tables_or_over_each_other() {
        let tables = tables();
        for keys in [false, true] {
            let (placed, xs, _) = place(&tables, keys);
            let routes = routes(&placed, xs);
            let mut upright = Vec::new();
            for (j, r) in JOINS.iter().zip(&routes) {
                for s in r.windows(2) {
                    let (x0, x1) = (s[0].0.min(s[1].0), s[0].0.max(s[1].0));
                    let (y0, y1) = (s[0].1.min(s[1].1), s[0].1.max(s[1].1));
                    for p in &placed {
                        let inside =
                            x1 > p.x && x0 < p.x + CARD_W && y1 > p.y && y0 < p.y + p.height();
                        assert!(!inside, "{} to {} through {}", j.from, j.to, p.table.name);
                    }
                    if x0 == x1 {
                        upright.push(x0);
                    }
                }
            }
            let n = upright.len();
            upright.sort_unstable();
            upright.dedup();
            assert_eq!(upright.len(), n);
        }
    }
}
