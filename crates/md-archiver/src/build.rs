//! The build of one date (spec D3–D6, R1–R11): replay of the date before
//! (carry-in, no rows) and of the date, per topic, into `.tmp` files next to
//! their final L1 paths. Committing the files is [`crate::commit`].

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex};

use md_core::adapter::{Instrument, MarketDataAdapter, Route};
use md_core::{BookUpdate, Normalized, OrderBook, SeqRule, Side, StreamKey};
use lake_dag::{Job, Recorder, Task};
use md_lake::fs::Fs;
use md_lake::qraw::{Record, Src};
use md_lake::time::{DAY_NS, HOUR_NS, date, date_start};
use serde_json::{Value, json};

use crate::input::{
    ConnInfo, ConnKey, DateState, FileKind, InputError, InstrumentsInEffect, L0File, LaterHours,
    NoteRec, Pass1, RecRef, Refusal, Response, Topic, date_state, for_each_record, l0_dates,
};
use crate::metrics::TradePx;
use crate::parquet_out::{FileWriter, WriteError, WriteSettings};
use crate::registry::{ChannelKind, Venue};
use crate::rows::{
    BookRow, Common, GapRow, InstrumentRow, L1Row, Lineage, TickerRow, TradeRow, cells,
};
use crate::table::Table;

/// Dates of instruments responses a record may use: its file's date and
/// the seven before (spec D3).
pub const INSTRUMENT_LOOKBACK_DAYS: i64 = 7;

/// Rows written between two disk-floor checks (judgement: about every
/// 30 MB of L1).
pub const DISK_CHECK_ROWS: u64 = 100_000;

/// Complete hours a replay may hold while the topics before it in the same
/// files have not written those hours yet; then it waits (ADR-048;
/// judgement).
pub const MAX_WAITING_HOURS: usize = 2;

/// Called before each new file: `Err` stops the build (spec R7).
#[derive(Clone)]
pub struct DiskCheck(pub std::sync::Arc<dyn Fn() -> Result<(), String> + Send + Sync>);

impl std::fmt::Debug for DiskCheck {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DiskCheck")
    }
}

#[derive(Debug, Clone)]
pub struct Settings {
    /// Channels written as one `day.parquet` per date (lake contract 3.1).
    pub small_channels: BTreeSet<String>,
    pub write: WriteSettings,
    /// Topics replayed at once; their rows are written in symbol order.
    pub threads: usize,
    pub disk_check: Option<DiskCheck>,
    /// The results of the date's five tasks.
    pub tasks: Recorder,
    /// Test only (`MD_ARCHIVER_TEST_HOLD_DATE=1`, `tests/memory.rs`): a
    /// replay writes its rows only at its end, holding the whole date as
    /// the build did before ADR-048. The bytes are the same.
    pub hold_date: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            small_channels: ["publicTrade", "tickers"].map(String::from).into(),
            write: WriteSettings::default(),
            threads: 4,
            disk_check: None,
            tasks: Recorder::default(),
            hold_date: false,
        }
    }
}

#[derive(Debug)]
pub enum BuildError {
    Io(io::Error),
    Refuse(Refusal),
    /// The date (or the date before) is not day-sealed yet.
    Wait(String),
    Write(WriteError),
    /// A defect of this crate (two gap rows with one key, a row the schema
    /// does not take). Nothing is committed.
    Defect(String),
    /// Free disk space fell below the floor (spec R7).
    Disk(String),
    /// A trade was received long after it was made, so it may repeat one
    /// whose id is forgotten: build with every id kept.
    OldTrade,
}

impl std::fmt::Display for BuildError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BuildError::Io(e) => write!(f, "{e}"),
            BuildError::Refuse(r) => write!(f, "refused: {}", r.0),
            BuildError::Wait(w) => write!(f, "waiting: {w}"),
            BuildError::Write(e) => write!(f, "{e}"),
            BuildError::Defect(e) => write!(f, "defect: {e}"),
            BuildError::Disk(e) => write!(f, "disk: {e}"),
            BuildError::OldTrade => write!(f, "a trade came more than 30 minutes late"),
        }
    }
}

impl std::error::Error for BuildError {}

impl From<io::Error> for BuildError {
    fn from(e: io::Error) -> Self {
        BuildError::Io(e)
    }
}

impl From<WriteError> for BuildError {
    fn from(e: WriteError) -> Self {
        BuildError::Write(e)
    }
}

impl From<InputError> for BuildError {
    fn from(e: InputError) -> Self {
        match e {
            InputError::Io(e) => BuildError::Io(e),
            InputError::Refuse(r) => BuildError::Refuse(r),
        }
    }
}

/// One file the build wrote under its `.tmp` name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuiltFile {
    pub path: String,
    pub table: Table,
    pub rows: u64,
}

/// What a build wrote: the files in path order, the gap file last, and
/// the facts of the date's content (ADR-046).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Built {
    pub date: String,
    pub files: Vec<BuiltFile>,
    pub gap_rows_by_kind: BTreeMap<String, u64>,
    /// Trade rows dropped with no handover row of their connection pair.
    pub unattributed_trade_drops: u64,
    /// The L0 bytes of the date (for the disk check of spec R7).
    pub l0_bytes: u64,
    /// The on-disk bytes of the date's L0 files by channel (session files
    /// under `_session`).
    pub l0_bytes_by_channel: BTreeMap<String, u64>,
    /// Trade rows of the date dropped by de-duplication (the only table
    /// with one).
    pub trade_dup_rows: u64,
    /// Book rows of the date after which the replayed book had best bid
    /// ≥ best ask.
    pub crossed_book_rows: u64,
    /// The date's trade prices per (market, symbol) of a trade channel.
    pub trade_px: BTreeMap<(String, String), TradePx>,
    /// The most L1 rows one topic's replay held in memory at once (ADR-048).
    pub max_rows_held: u64,
}

/// The `channel` of a session file in [`Built::l0_bytes_by_channel`].
pub const SESSION_CHANNEL: &str = "_session";

pub fn tmp_path(path: &str) -> String {
    format!("{path}.tmp")
}

fn prev_date(d: &str) -> Option<String> {
    date_start(d).map(|s| date(s - DAY_NS))
}

/// The files of `date` and of the date before, or why they cannot be built.
pub fn inputs(fs: &dyn Fs, venue: &str, d: &str) -> Result<(Vec<L0File>, Vec<L0File>), BuildError> {
    let cur = match date_state(fs, venue, d)? {
        DateState::Sealed(f) => f,
        DateState::NoL0 => return Err(BuildError::Wait(format!("{d} has no L0"))),
        DateState::NotSealed(why) => return Err(BuildError::Wait(format!("{d}: {why}"))),
    };
    let p = prev_date(d).ok_or_else(|| BuildError::Defect(format!("date {d}")))?;
    let prev = match date_state(fs, venue, &p)? {
        DateState::Sealed(f) => f,
        DateState::NoL0 => Vec::new(),
        DateState::NotSealed(why) => {
            return Err(BuildError::Wait(format!(
                "the date before, {p}, is not day-sealed ({why})"
            )));
        }
    };
    Ok((prev, cur))
}

/// The topics with records of the newest date before `d` that has any, and
/// when the last record of each was received: what a `collector_down` note
/// of `d` is about when neither `d` nor the date before has data (contract
/// 3.5).
fn last_topics(
    fs: &dyn Fs,
    venue: &str,
    d: &str,
) -> Result<BTreeMap<Topic, Option<i64>>, BuildError> {
    for p in l0_dates(fs, venue)?.iter().rev().filter(|p| p.as_str() < d) {
        if let DateState::Sealed(files) = date_state(fs, venue, p)? {
            let topics: BTreeMap<Topic, Option<i64>> = files
                .iter()
                .filter(|f| f.records > 0)
                .filter_map(|f| Some((f.topic()?, f.last_recv_ns)))
                .collect();
            if !topics.is_empty() {
                return Ok(topics);
            }
        }
    }
    Ok(BTreeMap::new())
}

/// The `collector_down` rows of a restart after more than a whole date
/// without data, when no note covers it: the seal looked back only 48 hours
/// for the session before (until 2026-12-25), so a longer outage left
/// nothing about the time between the last record and the next full hour.
fn long_outage_rows(
    ctx: &Ctx,
    last: &BTreeMap<Topic, Option<i64>>,
    noted: &[GapRow],
) -> Vec<GapRow> {
    let mut rows = Vec::new();
    for (topic, carriers) in &ctx.carriers {
        let first = carriers
            .iter()
            .map(|c| (&ctx.conn(c).topics[topic], c))
            .min_by_key(|(ev, _)| ev.recv_ns);
        let (Some((ev, conn)), Some(Some(from))) = (first, last.get(topic)) else {
            continue;
        };
        let is_noted = noted.iter().any(|g| {
            g.kind == "collector_down"
                && (&g.market, &g.channel, &g.symbol)
                    == (&topic.market, &topic.channel, &topic.symbol)
                && g.start_recv_ns < ctx.day_start
                && g.end_recv_ns.is_some()
        });
        if is_noted {
            continue;
        }
        rows.push(GapRow {
            conn_id: None,
            start_recv_ns: *from,
            end_recv_ns: Some(ev.recv_ns),
            detail: compact(json!({ "next_session_ns": conn.session_ns })),
            l0_file_id: Some(ev.l0_file_id.clone()),
            rec_no: Some(ev.rec_no as i64),
            ..gap(
                topic,
                "collector_down",
                &Lineage {
                    conn_id: 0,
                    frame_no: 0,
                    l0_file_id: String::new(),
                    rec_no: 0,
                },
            )
        });
    }
    rows
}

/// The instruments responses of `market` over the dates before `d` and `d`.
fn responses(
    fs: &dyn Fs,
    venue: &dyn Venue,
    d: &str,
    market: &str,
) -> Result<Vec<(String, Response)>, BuildError> {
    let mut out = Vec::new();
    let start = date_start(d).ok_or_else(|| BuildError::Defect(format!("date {d}")))?;
    for back in (0..=INSTRUMENT_LOOKBACK_DAYS + 1).rev() {
        let day = date(start - back * DAY_NS);
        let files = match date_state(fs, venue.name(), &day)? {
            DateState::Sealed(f) => f,
            _ => continue,
        };
        for f in files
            .iter()
            .filter(|f| matches!(&f.kind, FileKind::Instruments { market: m } if m == market))
        {
            for_each_record(fs, f, |rec_no, _, r| {
                if r.src != Src::Rest {
                    return;
                }
                // A body that does not parse is a parse_error row of its own
                // date's build; it gives no instrument row.
                if let Ok(rows) = venue.parse_instruments(market, &r.payload, r.recv_ns) {
                    out.push((
                        day.clone(),
                        Response {
                            at: RecRef {
                                l0_file_id: f.l0_file_id.clone(),
                                rec_no,
                                recv_ns: r.recv_ns,
                            },
                            rows,
                        },
                    ));
                }
            })?;
        }
    }
    Ok(out)
}

/// The instruments in effect for records of files dated `file_date`.
fn window(all: &[(String, Response)], file_date: &str) -> InstrumentsInEffect {
    let end = date_start(file_date).unwrap_or(0);
    let first = date(end - INSTRUMENT_LOOKBACK_DAYS * DAY_NS);
    InstrumentsInEffect::new(
        all.iter()
            .filter(|(d, _)| d.as_str() >= first.as_str() && d.as_str() <= file_date)
            .map(|(_, r)| r.clone())
            .collect(),
    )
}

fn compact(v: Value) -> String {
    // serde_json's Map is a BTreeMap here (no preserve_order feature), so
    // keys are sorted.
    v.to_string()
}

fn lin(file: &L0File, rec_no: u64, r: &Record) -> Lineage {
    Lineage {
        conn_id: i64::from(r.conn_id),
        frame_no: i64::try_from(r.frame_no).unwrap_or(i64::MAX),
        l0_file_id: file.l0_file_id.clone(),
        rec_no: i64::try_from(rec_no).unwrap_or(i64::MAX),
    }
}

/// The context of one date's build.
struct Ctx<'a> {
    venue: &'a dyn Venue,
    date: String,
    day_start: i64,
    pass1: Pass1,
    /// Connections that carry each topic.
    carriers: BTreeMap<Topic, Vec<ConnKey>>,
    /// Instruments in effect per `(market, file date)`.
    instruments: BTreeMap<(String, String), InstrumentsInEffect>,
    /// Keep the id of every trade until the end.
    all_ids: bool,
}

impl Ctx<'_> {
    fn conn(&self, c: &ConnKey) -> &ConnInfo {
        &self.pass1.conns[c]
    }

    /// Whether another connection that carries `topic` is alive at `t`.
    fn alive_other(&self, topic: &Topic, not: &ConnKey, t: i64) -> Vec<&ConnKey> {
        self.carriers
            .get(topic)
            .map(|v| {
                v.iter()
                    .filter(|c| *c != not)
                    .filter(|c| {
                        let i = self.conn(c);
                        i.first_ns <= t && t <= i.last_ns
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// When the book of `topic` on followed connection `f` ends because no
    /// connection can carry it on (spec R2, final review F1): `f`'s last
    /// record, moved on only through a pending handover, that is a
    /// connection alive at that time that has sent nothing of the topic yet
    /// (its first record of the topic is later). A connection that already
    /// sends the topic is not applied to this book, so following it would
    /// freeze the book while rows go missing.
    fn chain_end(&self, topic: &Topic, f: &ConnKey) -> i64 {
        let mut seen: BTreeSet<&ConnKey> = BTreeSet::from([f]);
        let mut e = self.conn(f).last_ns;
        loop {
            let pending: Vec<&ConnKey> = self
                .alive_other(topic, f, e)
                .into_iter()
                .filter(|c| !seen.contains(*c))
                .filter(|c| {
                    self.conn(c)
                        .topics
                        .get(topic)
                        .is_some_and(|r| r.recv_ns > e)
                })
                .collect();
            let next = pending
                .iter()
                .map(|c| self.conn(c).last_ns)
                .fold(e, i64::max);
            seen.extend(pending.iter().copied());
            if pending.is_empty() || next == e {
                return e;
            }
            e = next;
        }
    }

    fn in_date(&self, file: &L0File) -> bool {
        file.date == self.date
    }

    fn hour_of(&self, recv_ns: i64) -> usize {
        (recv_ns - self.day_start).div_euclid(HOUR_NS).clamp(0, 23) as usize
    }
}

/// Times at which notes end the book state of each topic (spec D4).
fn note_ends(ctx: &Ctx, topics: &BTreeSet<Topic>) -> BTreeMap<Topic, Vec<i64>> {
    let mut out: BTreeMap<Topic, Vec<i64>> = BTreeMap::new();
    for n in &ctx.pass1.notes {
        let kind = n.body["note"].as_str().unwrap_or("");
        if !matches!(kind, "collector_down" | "disk_floor" | "stale") {
            continue;
        }
        let Some(start) = n.body["start_recv_ns"].as_i64() else {
            continue;
        };
        for t in covered(ctx, n, topics) {
            out.entry(t).or_default().push(start);
        }
    }
    for v in out.values_mut() {
        v.sort_unstable();
    }
    out
}

/// The topics a note is about (spec D5).
fn covered(ctx: &Ctx, n: &NoteRec, topics: &BTreeSet<Topic>) -> Vec<Topic> {
    if let Some(list) = n.body["topics"].as_array() {
        return list
            .iter()
            .filter_map(|t| {
                Some(Topic {
                    market: t["market"].as_str()?.to_string(),
                    channel: t["channel"].as_str()?.to_string(),
                    symbol: t["symbol"].as_str()?.to_string(),
                })
            })
            .collect();
    }
    match n.body["conn_id"]
        .as_u64()
        .and_then(|c| u32::try_from(c).ok())
    {
        Some(conn_id) => {
            let key = ConnKey {
                collector: n.writer.clone(),
                session_ns: n.writer_start_ns,
                conn_id,
            };
            ctx.pass1
                .conns
                .get(&key)
                .map(|i| i.topics.keys().cloned().collect())
                .unwrap_or_default()
        }
        None => topics.iter().cloned().collect(),
    }
}

/// The connection an open file of a `crash_truncate` note belongs to.
fn crashed_conn(file: &str) -> Option<ConnKey> {
    match md_lake::paths::L0Path::parse(file).ok()? {
        md_lake::paths::L0Path::Open {
            collector,
            session_ns,
            conn_id,
            ..
        } => Some(ConnKey {
            collector,
            session_ns,
            conn_id,
        }),
        _ => None,
    }
}

/// Gap rows of notes and of reconnects (spec D5, R1).
fn note_and_reconnect_rows(ctx: &Ctx, topics: &BTreeSet<Topic>, files: &[L0File]) -> Vec<GapRow> {
    let mut rows = Vec::new();
    let in_d: BTreeSet<&str> = files
        .iter()
        .filter(|f| ctx.in_date(f))
        .map(|f| f.l0_file_id.as_str())
        .collect();
    let mut downs: Vec<(Topic, i64, i64)> = Vec::new();
    for n in &ctx.pass1.notes {
        let kind = n.body["note"].as_str().unwrap_or("");
        let start = n.body["start_recv_ns"].as_i64().unwrap_or(n.at.recv_ns);
        let end = n.body["end_recv_ns"].as_i64();
        let cov = if kind == "crash_truncate" {
            match n.body["detail"]["file"].as_str().and_then(crashed_conn) {
                Some(c) => ctx
                    .pass1
                    .conns
                    .get(&c)
                    .map(|i| i.topics.keys().cloned().collect())
                    .unwrap_or_default(),
                // About a collector's session file: no row (contract 3.5).
                None => Vec::new(),
            }
        } else {
            covered(ctx, n, topics)
        };
        if kind == "collector_down" {
            for t in &cov {
                downs.push((t.clone(), start, end.unwrap_or(i64::MAX)));
            }
        }
        let kind: &'static str = match kind {
            "clock_step" => "clock_step",
            "crash_truncate" => "crash_truncate",
            "collector_down" => "collector_down",
            "overflow" => "overflow",
            "disk_floor" => "disk_floor",
            "stale" => "stale",
            _ => continue,
        };
        if !in_d.contains(n.at.l0_file_id.as_str()) {
            continue;
        }
        let conn_id = if kind == "crash_truncate" {
            n.body["detail"]["file"]
                .as_str()
                .and_then(crashed_conn)
                .map(|c| i64::from(c.conn_id))
        } else {
            n.body["conn_id"].as_i64()
        };
        let detail = match &n.body["detail"] {
            Value::Object(m) => compact(Value::Object(m.clone())),
            _ => "{}".into(),
        };
        for t in cov {
            rows.push(GapRow {
                market: t.market,
                symbol: t.symbol,
                channel: t.channel,
                kind,
                conn_id,
                start_recv_ns: start,
                end_recv_ns: end,
                last_good_update_id: None,
                next_update_id: None,
                detail: detail.clone(),
                l0_file_id: Some(n.at.l0_file_id.clone()),
                rec_no: Some(n.at.rec_no as i64),
            });
        }
    }
    // Reconnects (R1).
    for (topic, carriers) in &ctx.carriers {
        for a in carriers {
            let ai = ctx.conn(a);
            if !ctx.alive_other(topic, a, ai.last_ns).is_empty() {
                continue;
            }
            let Some(b) = carriers
                .iter()
                .filter(|c| ctx.conn(c).first_ns > ai.last_ns)
                .min_by_key(|c| (ctx.conn(c).first_ns, (*c).clone()))
            else {
                continue;
            };
            let ev = &ctx.conn(b).topics[topic];
            if !in_d.contains(ev.l0_file_id.as_str()) {
                continue;
            }
            let other_session =
                (a.collector.as_str(), a.session_ns) != (b.collector.as_str(), b.session_ns);
            if other_session
                && downs
                    .iter()
                    .any(|(t, s, e)| t == topic && *s <= ev.recv_ns && ai.last_ns <= *e)
            {
                continue;
            }
            rows.push(GapRow {
                market: topic.market.clone(),
                symbol: topic.symbol.clone(),
                channel: topic.channel.clone(),
                kind: "reconnect",
                conn_id: Some(i64::from(b.conn_id)),
                start_recv_ns: ai.last_ns,
                end_recv_ns: Some(ev.recv_ns),
                last_good_update_id: None,
                next_update_id: None,
                detail: compact(json!({
                    "from_conn_id": a.conn_id,
                    "from_session_ns": a.session_ns,
                    "to_conn_id": b.conn_id,
                    "to_session_ns": b.session_ns,
                })),
                l0_file_id: Some(ev.l0_file_id.clone()),
                rec_no: Some(ev.rec_no as i64),
            });
        }
    }
    rows
}

fn gap(topic: &Topic, kind: &'static str, lineage: &Lineage) -> GapRow {
    GapRow {
        market: topic.market.clone(),
        symbol: topic.symbol.clone(),
        channel: topic.channel.clone(),
        kind,
        conn_id: Some(lineage.conn_id),
        start_recv_ns: 0,
        end_recv_ns: None,
        last_good_update_id: None,
        next_update_id: None,
        detail: "{}".into(),
        l0_file_id: Some(lineage.l0_file_id.clone()),
        rec_no: Some(lineage.rec_no),
    }
}

fn parse_error(topic: &Topic, lineage: &Lineage, recv_ns: i64, why: &str) -> GapRow {
    GapRow {
        start_recv_ns: recv_ns,
        end_recv_ns: Some(recv_ns),
        detail: compact(json!({ "error": why })),
        ..gap(topic, "parse_error", lineage)
    }
}

/// The adapter for a symbol's instrument row, rebuilt when the row changes.
struct AdapterCache {
    market: String,
    inst: Option<Instrument>,
    adapter: Option<Box<dyn MarketDataAdapter + Send>>,
}

impl AdapterCache {
    fn new(market: &str) -> Self {
        Self {
            market: market.to_string(),
            inst: None,
            adapter: None,
        }
    }

    fn get(
        &mut self,
        venue: &dyn Venue,
        inst: &Instrument,
    ) -> Option<&(dyn MarketDataAdapter + Send)> {
        if self.inst.as_ref() != Some(inst) {
            self.adapter = venue.adapter(&self.market, std::slice::from_ref(inst));
            self.inst = Some(inst.clone());
        }
        self.adapter.as_deref()
    }
}

/// A parsed record of a topic file, or why it is a `parse_error`.
fn parse_record(
    ctx: &Ctx,
    cache: &mut AdapterCache,
    topic: &Topic,
    file: &L0File,
    r: &Record,
) -> Result<(Vec<Normalized>, Instrument), String> {
    if r.src != Src::WebSocket {
        return Err(format!("a src {} record in a topic file", r.src.byte()));
    }
    let inst = ctx
        .instruments
        .get(&(topic.market.clone(), file.date.clone()))
        .and_then(|w| w.row(&topic.symbol, r.recv_ns))
        .ok_or_else(|| format!("no instrument row for {}", topic.symbol))?
        .clone();
    let a = cache
        .get(ctx.venue, &inst)
        .ok_or_else(|| format!("no adapter for market {}", topic.market))?;
    let key = StreamKey::new(topic.channel.clone(), topic.symbol.clone());
    // `parse` refuses a frame of another stream (md-core's trait), so the
    // route is read only to name why.
    a.parse(&key, &r.payload, r.recv_ns)
        .map(|v| (v, inst))
        .map_err(|e| match a.route(&r.payload) {
            Route::Stream(k) if k == key => e.reason,
            other => format!("the record routes to {other:?}"),
        })
}

/// What one topic's replay leaves after its rows went to the files: its
/// gap rows and the facts of ADR-046.
#[derive(Default)]
struct TopicOut {
    gaps: Vec<GapRow>,
    unattributed_drops: u64,
    /// Trade rows of the date dropped by de-duplication.
    dup_rows: u64,
    /// Book rows of the date after which the book was crossed.
    crossed: u64,
    /// The prices of the date's trade rows (a trade channel).
    trade_px: Vec<f64>,
    /// The most rows the replay held at once.
    max_held: u64,
}

/// Rows of one topic not yet written, by the hour of their `recv_ns`
/// ([`Ctx::hour_of`]). Every sort key starts with `recv_ns`, so the sorted
/// hours one after another are the sorted day: a day file takes them in
/// hour order like an hour file takes its one hour (ADR-048).
struct Hours<R> {
    rows: BTreeMap<usize, Vec<R>>,
    /// Hours below this one were handed to the files.
    sent: usize,
    /// A row came for an hour already handed over: a defect of the
    /// completeness rule. Nothing is committed.
    late: Option<usize>,
    held: u64,
    max_held: u64,
}

impl<R> Hours<R> {
    fn new() -> Self {
        Self {
            rows: BTreeMap::new(),
            sent: 0,
            late: None,
            held: 0,
            max_held: 0,
        }
    }

    /// Adds a row; returns where it is.
    fn add(&mut self, h: usize, row: R) -> (usize, usize) {
        if h < self.sent {
            self.late.get_or_insert(h);
        }
        let v = self.rows.entry(h).or_default();
        v.push(row);
        self.held += 1;
        self.max_held = self.max_held.max(self.held);
        (h, v.len() - 1)
    }

    /// Takes the hours below `bound`.
    fn take_below(&mut self, bound: usize) -> Vec<(usize, Vec<R>)> {
        let rest = self.rows.split_off(&bound);
        let done = std::mem::replace(&mut self.rows, rest);
        self.sent = self.sent.max(bound);
        let out: Vec<(usize, Vec<R>)> = done.into_iter().collect();
        self.held -= out.iter().map(|(_, v)| v.len() as u64).sum::<u64>();
        out
    }

    fn check(&self, topic: &Topic) -> Result<(), BuildError> {
        match self.late {
            Some(h) => Err(BuildError::Defect(format!(
                "{} {}: a row for hour {h} after the hour was written",
                topic.channel, topic.symbol
            ))),
            None => Ok(()),
        }
    }
}

/// What is left to read of one topic's files, by hour (ADR-048).
struct Left<'c> {
    /// [`Settings::hold_date`]: nothing is complete before the end.
    hold: bool,
    hours: Vec<Option<&'c LaterHours>>,
    /// The least hour of the files from each on (one more at the end).
    after: Vec<Option<i64>>,
    day_hour: i64,
}

impl<'c> Left<'c> {
    fn new(ctx: &'c Ctx, files: &[&L0File], hold: bool) -> Self {
        // A file pass 1 did not see counts as one that holds the earliest
        // hour: nothing is written early because of it.
        let hours: Vec<Option<&LaterHours>> = files
            .iter()
            .map(|f| ctx.pass1.later_hours.get(&f.l0_file_id))
            .collect();
        let mut after = vec![None; files.len() + 1];
        for i in (0..files.len()).rev() {
            let here = hours[i].map_or(Some(i64::MIN), |l| l.least_from(0));
            after[i] = match (here, after[i + 1]) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
        }
        Self {
            hold,
            hours,
            after,
            day_hour: ctx.day_start.div_euclid(HOUR_NS),
        }
    }

    /// The least hour of the date (0–23, as [`Ctx::hour_of`]) of the records
    /// from record `rec_no` of file `fi` on; `usize::MAX` when none is left.
    fn least(&self, fi: usize, rec_no: u64) -> usize {
        if self.hold {
            return 0;
        }
        let here = self.hours[fi].map_or(Some(i64::MIN), |l| l.least_from(rec_no));
        let least = match (here, self.after[fi + 1]) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        least.map_or(usize::MAX, |h| {
            h.saturating_sub(self.day_hour).clamp(0, 23) as usize
        })
    }
}

/// The sorted rows of one topic for one output file.
enum Batch {
    Book(Vec<BookRow>),
    Trade(Vec<TradeRow>),
    Ticker(Vec<TickerRow>),
}

/// Marks a topic of the chunk that finished and wrote everything.
const DONE: usize = usize::MAX;

/// The open files of the date, shared by the replays of a chunk of topics.
/// In every file the rows of a topic follow all rows of the topics before
/// it (R6): a replay writes an hour only when every topic before it in the
/// same `(market, channel)` will write nothing more to that file (ADR-048).
struct Writer<'a> {
    turns: Mutex<Turns<'a>>,
    moved: Condvar,
}

struct Turns<'a> {
    out: Out<'a>,
    /// Per topic of the chunk: the hours below which it writes nothing
    /// more, [`DONE`] when it has finished.
    released: Vec<usize>,
    /// Per topic of the chunk: its replay failed.
    failed: Vec<bool>,
}

impl<'a> Writer<'a> {
    fn lock(&self) -> Result<std::sync::MutexGuard<'_, Turns<'a>>, BuildError> {
        self.turns
            .lock()
            .map_err(|_| BuildError::Defect("a replay thread panicked while writing".into()))
    }
}

/// One replay's side of the [`Writer`].
struct Slot<'w, 'a> {
    w: &'w Writer<'a>,
    k: usize,
    /// The topics before this one in the chunk with the same files.
    after: Vec<usize>,
    topic: &'w Topic,
    small: bool,
    hold: bool,
    /// Complete hours not yet written, sorted.
    waiting: BTreeMap<usize, Batch>,
    done: bool,
}

impl Slot<'_, '_> {
    fn may_write(&self, released: &[usize], h: usize) -> bool {
        self.after.iter().all(|&j| {
            if self.small {
                released[j] == DONE
            } else {
                released[j] > h
            }
        })
    }

    /// Takes complete hours and says that every hour below `bound` is
    /// complete; writes what is its turn, and waits while more than
    /// [`MAX_WAITING_HOURS`] wait for their turn (`all`: until none does).
    fn complete(
        &mut self,
        hours: Vec<(usize, Batch)>,
        bound: usize,
        all: bool,
    ) -> Result<(), BuildError> {
        self.waiting.extend(hours);
        let mut g = self.w.lock()?;
        loop {
            while let Some(&h) = self.waiting.keys().next() {
                if !self.may_write(&g.released, h) {
                    break;
                }
                if let Some(b) = self.waiting.remove(&h) {
                    g.out.push_batch(self.topic, self.small, h, b)?;
                }
            }
            let upto = self
                .waiting
                .keys()
                .next()
                .map_or(bound, |h| (*h).min(bound));
            if g.released[self.k] != upto {
                g.released[self.k] = upto;
                self.w.moved.notify_all();
            }
            let wait = if all {
                !self.waiting.is_empty()
            } else {
                self.waiting.len() > MAX_WAITING_HOURS
            };
            if !wait {
                return Ok(());
            }
            if self.after.iter().any(|&j| g.failed[j]) {
                return Err(BuildError::Defect(
                    "the replay of a topic before this one failed".into(),
                ));
            }
            g =
                self.w.moved.wait(g).map_err(|_| {
                    BuildError::Defect("a replay thread panicked while writing".into())
                })?;
        }
    }

    /// Writes the rest once it is its turn.
    fn finish(mut self) -> Result<(), BuildError> {
        self.complete(Vec::new(), DONE, true)?;
        self.done = true;
        Ok(())
    }
}

impl Drop for Slot<'_, '_> {
    fn drop(&mut self) {
        if !self.done {
            let mut g = self.w.turns.lock().unwrap_or_else(|e| e.into_inner());
            g.failed[self.k] = true;
            self.w.moved.notify_all();
        }
    }
}

/// Sends the hours of `rows` below `bound`, each sorted, and says that the
/// hours below `bound` are complete.
fn send_book(
    rows: &mut Hours<BookRow>,
    bound: usize,
    slot: &mut Slot,
    topic: &Topic,
) -> Result<(), BuildError> {
    rows.check(topic)?;
    let hours = rows
        .take_below(bound)
        .into_iter()
        .map(|(h, mut v)| {
            v.sort_by(|a, b| a.sort_key().cmp(&b.sort_key()));
            (h, Batch::Book(v))
        })
        .collect();
    slot.complete(hours, bound, false)
}

/// Per connection: sequence tracking (spec D4, R8).
#[derive(Default)]
struct ConnSeq {
    had_snapshot: bool,
    /// `Some` while tracking is alive: the last `update_id` and the
    /// `recv_ns` of the last good message.
    run: Option<(i64, i64)>,
}

struct Book {
    ob: OrderBook,
    last: BookRow,
}

/// Book replay of one topic (spec D4, R2, R3, R8, R9).
struct BookReplay<'c, 'a> {
    ctx: &'c Ctx<'a>,
    topic: &'c Topic,
    depth: i64,
    rule: SeqRule,
    hours: Vec<i64>,
    next_hour: usize,
    ends: &'c [i64],
    next_end: usize,
    seq: HashMap<ConnKey, ConnSeq>,
    followed: Option<ConnKey>,
    book: Option<Book>,
    rows: Hours<BookRow>,
    out: TopicOut,
}

fn levels(l: &[md_core::Level]) -> (Vec<i64>, Vec<i64>) {
    (
        l.iter().map(|x| x.px).collect(),
        l.iter().map(|x| x.qty).collect(),
    )
}

fn book_row(u: &BookUpdate, kind: i64, depth: i64, lineage: Lineage) -> BookRow {
    let (bid_px, bid_qty) = levels(&u.bids);
    let (ask_px, ask_qty) = levels(&u.asks);
    BookRow {
        symbol: u.key.symbol.clone(),
        depth,
        kind,
        venue_ts_ns: u.venue_ts_ns,
        venue_cts_ns: u.venue_cts_ns,
        recv_ns: u.recv_ns,
        update_id: u.update_id,
        prev_update_id: u.prev_update_id,
        first_update_id: u.first_update_id,
        venue_seq: u.venue_seq,
        bid_px,
        bid_qty,
        ask_px,
        ask_qty,
        px_exp: i64::from(u.px_exp),
        qty_exp: i64::from(u.qty_exp),
        lineage,
    }
}

impl<'c, 'a> BookReplay<'c, 'a> {
    fn new(
        ctx: &'c Ctx<'a>,
        topic: &'c Topic,
        depth: i64,
        rule: SeqRule,
        small: bool,
        ends: &'c [i64],
    ) -> Self {
        let hours = if small {
            vec![ctx.day_start]
        } else {
            (0..24).map(|h| ctx.day_start + h * HOUR_NS).collect()
        };
        Self {
            ctx,
            topic,
            depth,
            rule,
            hours,
            next_hour: 0,
            ends,
            next_end: 0,
            seq: HashMap::new(),
            followed: None,
            book: None,
            rows: Hours::new(),
            out: TopicOut::default(),
        }
    }

    fn row(&mut self, row: BookRow) {
        let h = self.ctx.hour_of(row.recv_ns);
        self.rows.add(h, row);
    }

    /// Every hour below this is complete (ADR-048): no record from
    /// `rec_no` of file `fi` on can add a row to it (`left`), and no hour
    /// start not yet applied can (a checkpoint goes to its own hour).
    fn bound(&self, left: &Left, fi: usize, rec_no: u64) -> usize {
        let checkpoint = self
            .hours
            .get(self.next_hour)
            .map_or(usize::MAX, |h| self.ctx.hour_of(*h));
        left.least(fi, rec_no).min(checkpoint)
    }

    /// Applies every hour start at or before `t` (a record at the hour start
    /// is not before it, lake contract 3.2) and every end of book state
    /// before `t`, in time order (an hour start before an end at the same
    /// time).
    fn advance(&mut self, t: i64) {
        loop {
            let hour = self.hours.get(self.next_hour).copied().filter(|h| *h <= t);
            let note = self.ends.get(self.next_end).copied().filter(|e| *e < t);
            let conn_end = match (&self.book, &self.followed) {
                (Some(_), Some(f)) => Some(self.ctx.chain_end(self.topic, f)).filter(|e| *e < t),
                _ => None,
            };
            let end = match (note, conn_end) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
            match (hour, end) {
                (Some(h), e) if e.is_none_or(|e| h <= e) => {
                    self.checkpoint(h);
                    self.next_hour += 1;
                }
                (_, Some(e)) => {
                    self.book = None;
                    if note == Some(e) {
                        self.next_end += 1;
                    }
                }
                (None, None) => return,
                (Some(_), None) => unreachable!("handled by the first arm"),
            }
        }
    }

    fn checkpoint(&mut self, h: i64) {
        let Some(b) = &self.book else { return };
        let bids = b.ob.levels(md_core::BookSide::Bid);
        let asks = b.ob.levels(md_core::BookSide::Ask);
        let (bid_px, bid_qty) = levels(&bids);
        let (ask_px, ask_qty) = levels(&asks);
        let row = BookRow {
            kind: 2,
            // A checkpoint is not a message (lake contract 3.2).
            venue_cts_ns: None,
            recv_ns: h,
            bid_px,
            bid_qty,
            ask_px,
            ask_qty,
            ..b.last.clone()
        };
        self.row(row);
    }

    fn start_book(&mut self, c: &ConnKey, u: &BookUpdate, row: &BookRow) {
        let mut ob = OrderBook::new(None);
        ob.apply_snapshot(u);
        self.followed = Some(c.clone());
        self.book = Some(Book {
            ob,
            last: row.clone(),
        });
    }

    fn on_record(
        &mut self,
        file: &L0File,
        rec_no: u64,
        conn: Option<ConnKey>,
        r: &Record,
        parsed: Result<(Vec<Normalized>, Instrument), String>,
    ) {
        let t = r.recv_ns;
        self.advance(t);
        let emit = self.ctx.in_date(file);
        let lineage = lin(file, rec_no, r);
        let (msgs, conn) = match (parsed, conn) {
            (Ok((m, _)), Some(c)) => (m, c),
            (Ok(_), None) => {
                self.fail(emit, &lineage, t, "a WebSocket record without a connection");
                return;
            }
            (Err(why), _) => {
                self.fail(emit, &lineage, t, &why);
                return;
            }
        };
        for m in msgs {
            match m {
                Normalized::BookSnapshot(u) => self.snapshot(emit, &conn, &u, lineage.clone()),
                Normalized::BookDelta(u) => self.delta(emit, &conn, &u, lineage.clone()),
                other => {
                    self.fail(emit, &lineage, t, &format!("not a book message: {other:?}"));
                }
            }
        }
    }

    /// A `parse_error` of the symbol ends the book state (R3).
    fn fail(&mut self, emit: bool, lineage: &Lineage, t: i64, why: &str) {
        self.book = None;
        if emit {
            self.out.gaps.push(parse_error(self.topic, lineage, t, why));
        }
    }

    fn snapshot(&mut self, emit: bool, c: &ConnKey, u: &BookUpdate, lineage: Lineage) {
        let t = u.recv_ns;
        let row = book_row(u, 0, self.depth, lineage.clone());
        let s = self.seq.entry(c.clone()).or_default();
        let first = !s.had_snapshot;
        if s.run.is_some() && emit {
            self.out.gaps.push(GapRow {
                start_recv_ns: t,
                end_recv_ns: Some(t),
                ..gap(self.topic, "resnapshot", &lineage)
            });
        }
        s.had_snapshot = true;
        s.run = u.update_id.map(|id| (id, t)).or(Some((i64::MIN, t)));
        let mut applied = true;
        match self.followed.clone() {
            None => self.start_book(c, u, &row),
            Some(f) if &f == c => self.start_book(c, u, &row),
            Some(f) => {
                let (fi, ci) = (self.ctx.conn(&f), self.ctx.conn(c));
                if first && fi.first_ns < ci.first_ns && ci.first_ns <= fi.last_ns {
                    if emit {
                        self.out.gaps.push(GapRow {
                            start_recv_ns: t,
                            end_recv_ns: Some(t),
                            detail: compact(json!({
                                "from_conn_id": f.conn_id,
                                "to_conn_id": c.conn_id,
                            })),
                            ..gap(self.topic, "handover", &lineage)
                        });
                    }
                    self.start_book(c, u, &row);
                } else if fi.last_ns < t {
                    self.start_book(c, u, &row);
                } else {
                    applied = false;
                }
            }
        }
        if emit {
            if applied {
                self.count_crossed();
            }
            self.row(row);
        }
    }

    /// Counts a row of the date after which the book has best bid ≥ best
    /// ask (one exponent per book, R9).
    fn count_crossed(&mut self) {
        let Some(b) = &self.book else { return };
        if let (Some(bid), Some(ask)) = (b.ob.best_bid(), b.ob.best_ask()) {
            if bid.px >= ask.px {
                self.out.crossed += 1;
            }
        }
    }

    fn follows(&self, prev: i64, u: &BookUpdate) -> bool {
        match self.rule {
            SeqRule::PlusOne => u.update_id == prev.checked_add(1),
            SeqRule::PrevEquals => u.prev_update_id == Some(prev),
            SeqRule::None => true,
        }
    }

    fn delta(&mut self, emit: bool, c: &ConnKey, u: &BookUpdate, lineage: Lineage) {
        let t = u.recv_ns;
        let row = book_row(u, 1, self.depth, lineage.clone());
        let run = self.seq.get(c).and_then(|s| s.run);
        let mut broke = false;
        if let Some((prev, good_ns)) = run {
            if self.follows(prev, u) {
                if let Some(s) = self.seq.get_mut(c) {
                    s.run = Some((u.update_id.unwrap_or(prev), t));
                }
            } else {
                broke = true;
                if emit {
                    self.out.gaps.push(GapRow {
                        start_recv_ns: good_ns,
                        end_recv_ns: Some(t),
                        last_good_update_id: Some(prev).filter(|p| *p != i64::MIN),
                        next_update_id: u.update_id,
                        ..gap(self.topic, "seq_gap", &lineage)
                    });
                }
                if let Some(s) = self.seq.get_mut(c) {
                    s.run = None;
                }
                // R3: a break on any connection ends the book state.
                self.book = None;
            }
        }
        // A message of the topic on another connection after the followed
        // one ended, before any snapshot moved replay: the book missed it.
        if let Some(f) = self.followed.clone() {
            if &f != c && self.book.is_some() && self.ctx.conn(&f).last_ns < t {
                self.book = None;
            }
        }
        let mut applied = false;
        if !broke && run.is_some() && self.followed.as_ref() == Some(c) {
            if let Some(b) = &mut self.book {
                if (b.last.px_exp, b.last.qty_exp) != (row.px_exp, row.qty_exp) {
                    // R9: levels of two exponents never mix.
                    self.book = None;
                } else {
                    b.ob.apply_delta(u);
                    b.last = row.clone();
                    applied = true;
                }
            }
        }
        if emit && applied {
            self.count_crossed();
        }
        if emit {
            self.row(row);
        }
    }
}

fn side(s: Side) -> i64 {
    match s {
        Side::Buy => 1,
        Side::Sell => -1,
    }
}

/// One topic of the date: its rows go to `slot` hour by hour as each hour
/// is complete (ADR-048); returns its gap rows and facts.
fn replay_topic(
    fs: &dyn Fs,
    ctx: &Ctx,
    topic: &Topic,
    files: &[&L0File],
    ends: &[i64],
    slot: &mut Slot,
) -> Result<TopicOut, BuildError> {
    let kind = ctx.venue.channel_kind(&topic.channel);
    let mut cache = AdapterCache::new(&topic.market);
    match kind {
        Some(ChannelKind::Book { depth }) => {
            let rule = {
                let inst = Instrument {
                    symbol: topic.symbol.clone(),
                    status: String::new(),
                    tick_size: "1".into(),
                    lot_size: "1".into(),
                    px_exp: 0,
                    qty_exp: 0,
                    contract_type: None,
                    settle_coin: None,
                    venue_ts_ns: None,
                };
                ctx.venue
                    .adapter(&topic.market, &[inst])
                    .map(|a| {
                        a.seq_rule(&StreamKey::new(topic.channel.clone(), topic.symbol.clone()))
                    })
                    .unwrap_or(SeqRule::None)
            };
            let mut rp = BookReplay::new(ctx, topic, depth, rule, slot.small, ends);
            let left = Left::new(ctx, files, slot.hold);
            let mut sent = 0;
            let mut err = None;
            for (fi, f) in files.iter().enumerate() {
                for_each_record(fs, f, |rec_no, conn, r| {
                    if err.is_some() {
                        return;
                    }
                    let parsed = parse_record(ctx, &mut cache, topic, f, &r);
                    rp.on_record(f, rec_no, conn, &r, parsed);
                    let bound = rp.bound(&left, fi, rec_no + 1);
                    if bound > sent {
                        sent = bound;
                        if let Err(e) = send_book(&mut rp.rows, bound, slot, topic) {
                            err = Some(e);
                        }
                    }
                })?;
                if let Some(e) = err.take() {
                    return Err(e);
                }
            }
            rp.advance(ctx.day_start + DAY_NS);
            send_book(&mut rp.rows, DONE, slot, topic)?;
            rp.out.max_held = rp.rows.max_held;
            Ok(rp.out)
        }
        Some(ChannelKind::Trade) => replay_trades(fs, ctx, &mut cache, topic, files, slot),
        Some(ChannelKind::Ticker) => {
            let mut out = TopicOut::default();
            let mut rows: Hours<TickerRow> = Hours::new();
            let send = |rows: &mut Hours<TickerRow>, bound: usize, slot: &mut Slot| {
                rows.check(topic)?;
                let hours = rows
                    .take_below(bound)
                    .into_iter()
                    .map(|(h, mut v)| {
                        v.sort_by(|a, b| a.sort_key().cmp(&b.sort_key()));
                        (h, Batch::Ticker(v))
                    })
                    .collect();
                slot.complete(hours, bound, false)
            };
            let files: Vec<&L0File> = files.iter().copied().filter(|f| ctx.in_date(f)).collect();
            let left = Left::new(ctx, &files, slot.hold);
            let mut sent = 0;
            let mut err = None;
            for (fi, f) in files.iter().enumerate() {
                for_each_record(fs, f, |rec_no, _, r| {
                    if err.is_some() {
                        return;
                    }
                    let lineage = lin(f, rec_no, &r);
                    match parse_record(ctx, &mut cache, topic, f, &r) {
                        Ok((msgs, _)) => {
                            for m in msgs {
                                match m {
                                    Normalized::Ticker(k) => {
                                        let h = ctx.hour_of(k.recv_ns);
                                        rows.add(
                                            h,
                                            TickerRow {
                                                symbol: k.key.symbol.clone(),
                                                kind: if k.is_snapshot { 0 } else { 1 },
                                                venue_ts_ns: k.venue_ts_ns,
                                                recv_ns: k.recv_ns,
                                                last_px: k.last_px,
                                                mark_px: k.mark_px,
                                                index_px: k.index_px,
                                                funding_rate: k.funding_rate,
                                                next_funding_ns: k.next_funding_ns,
                                                open_interest: k.open_interest,
                                                best_bid_px: k.best_bid_px,
                                                best_bid_qty: k.best_bid_qty,
                                                best_ask_px: k.best_ask_px,
                                                best_ask_qty: k.best_ask_qty,
                                                px_exp: i64::from(k.px_exp),
                                                qty_exp: i64::from(k.qty_exp),
                                                ref_px_exp: i64::from(k.ref_px_exp),
                                                lineage: lineage.clone(),
                                            },
                                        );
                                    }
                                    other => out.gaps.push(parse_error(
                                        topic,
                                        &lineage,
                                        r.recv_ns,
                                        &format!("not a ticker message: {other:?}"),
                                    )),
                                }
                            }
                        }
                        Err(why) => out.gaps.push(parse_error(topic, &lineage, r.recv_ns, &why)),
                    }
                    let bound = left.least(fi, rec_no + 1);
                    if bound > sent {
                        sent = bound;
                        if let Err(e) = send(&mut rows, bound, slot) {
                            err = Some(e);
                        }
                    }
                })?;
                if let Some(e) = err.take() {
                    return Err(e);
                }
            }
            send(&mut rows, DONE, slot)?;
            out.max_held = rows.max_held;
            Ok(out)
        }
        Some(ChannelKind::Instruments) => Ok(TopicOut::default()),
        None => {
            let mut out = TopicOut::default();
            for f in files.iter().filter(|f| ctx.in_date(f)) {
                for_each_record(fs, f, |rec_no, _, r| {
                    let lineage = lin(f, rec_no, &r);
                    out.gaps.push(parse_error(
                        topic,
                        &lineage,
                        r.recv_ns,
                        &format!("channel {} is not parsed", topic.channel),
                    ));
                })?;
            }
            Ok(out)
        }
    }
}

/// A trade id as the de-duplication keeps it, for a day of ids in memory
/// (ADR-048): a lowercase hyphenated UUID (Bybit's form) as its 16 bytes,
/// any other id as it is. Two ids are equal exactly when their strings are.
#[derive(Debug, PartialEq, Eq, Hash)]
enum TradeId {
    Uuid([u8; 16]),
    Other(Box<str>),
}

/// Parts of the id table, so that growing it never holds two copies of the
/// whole table (judgement).
const ID_PARTS: usize = 16;

impl TradeId {
    fn of(id: &str) -> Self {
        let b = id.as_bytes();
        let mut out = [0u8; 16];
        let mut n = 0;
        let ok = b.len() == 36
            && b.iter().enumerate().all(|(i, c)| {
                if matches!(i, 8 | 13 | 18 | 23) {
                    return *c == b'-';
                }
                let v = match c {
                    b'0'..=b'9' => c - b'0',
                    b'a'..=b'f' => c - b'a' + 10,
                    _ => return false,
                };
                out[n / 2] |= if n % 2 == 0 { v << 4 } else { v };
                n += 1;
                true
            });
        if ok {
            TradeId::Uuid(out)
        } else {
            TradeId::Other(id.into())
        }
    }

    fn part(&self) -> usize {
        let last = match self {
            TradeId::Uuid(b) => b[15],
            TradeId::Other(s) => s.as_bytes().last().copied().unwrap_or(0),
        };
        usize::from(last) % ID_PARTS
    }
}

/// How long a trade id stays, and how late a trade may be received before
/// the ids of the whole date are needed. A repeat of a forgotten
/// id is at least the difference later than allowed, which leaves 30 minutes
/// for the difference of the two clocks (judgement, not a model).
/// All ids of two dates were about 60 % of the memory: 2.85 GiB for
/// 2026-12-05, 1.19 GiB now. Hashes of them could take two trades for one.
const ID_KEEP_NS: i64 = HOUR_NS;
const LATE_TRADE_NS: i64 = HOUR_NS / 2;

/// No connection, no row (in [`Kept`]).
const NONE: u32 = u32::MAX;

/// The occurrence of a trade id kept so far: the least `(recv_ns,
/// l0_file_id, rec_no)` seen, the first one of equal ones.
struct Kept {
    recv_ns: i64,
    rec_no: u64,
    /// The rank of its `l0_file_id` among the topic's files.
    file: u32,
    /// Its connection among the topic's, or [`NONE`].
    conn: u32,
    /// Its row in hour `hour` while the row is not written (a row of the
    /// date), or [`NONE`].
    row: u32,
    hour: u8,
}

/// Trades: the followed connection, handover rows and de-duplication over
/// the date before and the date (spec D4). A row is written with its hour
/// once the hour is complete: every record left to read is of a later hour,
/// so it has a later `recv_ns` and cannot be kept in place of a written row
/// (ADR-048). The ids of the last hour stay. A repeat of an older one is
/// received at least [`ID_KEEP_NS`] after its trade was made: a trade that
/// late is [`BuildError::OldTrade`], and with `ctx.all_ids` every id stays
/// until the end, so a repeat arriving hours later is still dropped.
fn replay_trades(
    fs: &dyn Fs,
    ctx: &Ctx,
    cache: &mut AdapterCache,
    topic: &Topic,
    files: &[&L0File],
    slot: &mut Slot,
) -> Result<TopicOut, BuildError> {
    let mut out = TopicOut::default();
    let mut followed: Option<ConnKey> = None;
    let mut ranks: Vec<&str> = files.iter().map(|f| f.l0_file_id.as_str()).collect();
    ranks.sort_unstable();
    let mut conns: Vec<ConnKey> = Vec::new();
    let mut kept: Vec<HashMap<TradeId, Kept>> = (0..ID_PARTS).map(|_| HashMap::new()).collect();
    // Per trade id: the connections of the date's rows dropped, attributed
    // to a handover pair at the end, when the kept occurrence is final.
    let mut lost: HashMap<TradeId, Vec<u32>> = HashMap::new();
    let mut handovers: Vec<(ConnKey, ConnKey, usize)> = Vec::new();
    let mut rows: Hours<Option<TradeRow>> = Hours::new();
    let send = |rows: &mut Hours<Option<TradeRow>>,
                bound: usize,
                slot: &mut Slot,
                px: &mut Vec<f64>|
     -> Result<(), BuildError> {
        rows.check(topic)?;
        let mut hours = Vec::new();
        for (h, v) in rows.take_below(bound) {
            let mut v: Vec<TradeRow> = v.into_iter().flatten().collect();
            if v.is_empty() {
                continue;
            }
            v.sort_by(|a, b| a.sort_key().cmp(&b.sort_key()));
            px.extend(v.iter().map(|r| r.px as f64 * 10f64.powi(r.px_exp as i32)));
            hours.push((h, Batch::Trade(v)));
        }
        slot.complete(hours, bound, false)
    };
    let left = Left::new(ctx, files, slot.hold);
    let mut sent = 0;
    let mut err = None;
    for (i, f) in files.iter().enumerate() {
        let emit = ctx.in_date(f);
        // No row of the date can repeat a trade seen before this.
        let ids_from = if ctx.all_ids || emit {
            i64::MIN
        } else {
            ctx.day_start - ID_KEEP_NS
        };
        let file = ranks.partition_point(|x| *x < f.l0_file_id.as_str()) as u32;
        for_each_record(fs, f, |rec_no, conn, r| {
            if err.is_some() {
                return;
            }
            let lineage = lin(f, rec_no, &r);
            let t = r.recv_ns;
            if let Some(c) = &conn {
                let first = ctx
                    .pass1
                    .conns
                    .get(c)
                    .and_then(|i| i.topics.get(topic))
                    .is_some_and(|ev| ev.l0_file_id == f.l0_file_id && ev.rec_no == rec_no);
                if first {
                    match followed.clone() {
                        None => followed = Some(c.clone()),
                        Some(fo) if &fo == c => {}
                        Some(fo) => {
                            let (fi, ci) = (ctx.conn(&fo), ctx.conn(c));
                            if fi.first_ns < ci.first_ns && ci.first_ns <= fi.last_ns {
                                if emit {
                                    handovers.push((fo.clone(), c.clone(), out.gaps.len()));
                                    out.gaps.push(GapRow {
                                        start_recv_ns: t,
                                        end_recv_ns: Some(t),
                                        detail: String::new(),
                                        ..gap(topic, "handover", &lineage)
                                    });
                                }
                                followed = Some(c.clone());
                            } else if fi.last_ns < t {
                                followed = Some(c.clone());
                            }
                        }
                    }
                }
            }
            let conn_at = conn
                .as_ref()
                .map_or(NONE, |c| match conns.iter().position(|x| x == c) {
                    Some(i) => i as u32,
                    None => {
                        conns.push(c.clone());
                        (conns.len() - 1) as u32
                    }
                });
            if t < ids_from {
                return;
            }
            match parse_record(ctx, cache, topic, f, &r) {
                Ok((msgs, _)) => {
                    for (idx, m) in msgs.into_iter().enumerate() {
                        match m {
                            Normalized::Trade(x) => {
                                if emit && !ctx.all_ids && t - x.venue_ts_ns > LATE_TRADE_NS {
                                    err.get_or_insert(BuildError::OldTrade);
                                    return;
                                }
                                let row = emit.then(|| TradeRow {
                                    symbol: x.key.symbol.clone(),
                                    venue_ts_ns: x.venue_ts_ns,
                                    recv_ns: x.recv_ns,
                                    trade_id: x.trade_id.clone(),
                                    side: side(x.side),
                                    px: x.px,
                                    qty: x.qty,
                                    px_exp: i64::from(x.px_exp),
                                    qty_exp: i64::from(x.qty_exp),
                                    venue_seq: x.venue_seq,
                                    flags: i64::from(x.flags),
                                    msg_idx: idx as i64,
                                    lineage: lineage.clone(),
                                });
                                let h = ctx.hour_of(t);
                                // The row's place in its hour, or NONE.
                                let mut add = |rows: &mut Hours<Option<TradeRow>>, row| {
                                    let (_, i) = rows.add(h, Some(row));
                                    u32::try_from(i).ok().filter(|i| *i != NONE).unwrap_or_else(
                                        || {
                                            err.get_or_insert(BuildError::Defect(
                                                "too many trade rows in one hour".into(),
                                            ));
                                            NONE
                                        },
                                    )
                                };
                                let id = TradeId::of(&x.trade_id);
                                let part = &mut kept[id.part()];
                                match part.get_mut(&id) {
                                    None => {
                                        let row = row.map_or(NONE, |row| add(&mut rows, row));
                                        part.insert(
                                            id,
                                            Kept {
                                                recv_ns: t,
                                                rec_no,
                                                file,
                                                conn: conn_at,
                                                row,
                                                hour: h as u8,
                                            },
                                        );
                                    }
                                    Some(k)
                                        if (t, file, rec_no) < (k.recv_ns, k.file, k.rec_no) =>
                                    {
                                        // This one is kept; the row kept so far is dropped.
                                        if k.row != NONE {
                                            let gone = rows
                                                .rows
                                                .get_mut(&usize::from(k.hour))
                                                .and_then(|v| v.get_mut(k.row as usize))
                                                .and_then(Option::take);
                                            if gone.is_none() {
                                                rows.late.get_or_insert(usize::from(k.hour));
                                            }
                                            out.dup_rows += 1;
                                            lost.entry(TradeId::of(&x.trade_id))
                                                .or_default()
                                                .push(k.conn);
                                        }
                                        let row = row.map_or(NONE, |row| add(&mut rows, row));
                                        *k = Kept {
                                            recv_ns: t,
                                            rec_no,
                                            file,
                                            conn: conn_at,
                                            row,
                                            hour: h as u8,
                                        };
                                    }
                                    Some(_) => {
                                        if emit {
                                            out.dup_rows += 1;
                                            lost.entry(id).or_default().push(conn_at);
                                        }
                                    }
                                }
                            }
                            other => {
                                if emit {
                                    out.gaps.push(parse_error(
                                        topic,
                                        &lineage,
                                        t,
                                        &format!("not a trade message: {other:?}"),
                                    ));
                                }
                            }
                        }
                    }
                }
                Err(why) => {
                    if emit {
                        out.gaps.push(parse_error(topic, &lineage, t, &why));
                    }
                }
            }
            let bound = left.least(i, rec_no + 1);
            if bound > sent {
                sent = bound;
                if let Err(e) = send(&mut rows, bound, slot, &mut out.trade_px) {
                    err = Some(e);
                }
                if !ctx.all_ids {
                    // Every record left is of hour `bound` or later. The
                    // ids of `lost` name the handover at the end.
                    let from = ctx.day_start + bound.min(24) as i64 * HOUR_NS - ID_KEEP_NS;
                    for part in &mut kept {
                        part.retain(|id, k| k.recv_ns >= from || lost.contains_key(id));
                        part.shrink_to_fit();
                    }
                }
            }
        })?;
        if let Some(e) = err.take() {
            return Err(e);
        }
    }
    send(&mut rows, DONE, slot, &mut out.trade_px)?;
    out.max_held = rows.max_held;
    let mut counts = vec![0u64; handovers.len()];
    let conn = |i: u32| conns.get(i as usize);
    for (id, conns_lost) in &lost {
        let keep = kept[id.part()].get(id).and_then(|k| conn(k.conn));
        for c in conns_lost {
            let lost_conn = conn(*c);
            let pair = |a: &ConnKey, b: &ConnKey| matches!((keep, lost_conn), (Some(x), Some(y)) if (x == a && y == b) || (x == b && y == a));
            match handovers.iter().position(|(a, b, _)| pair(a, b)) {
                Some(h) => counts[h] += 1,
                None => out.unattributed_drops += 1,
            }
        }
    }
    for ((from, to, at), n) in handovers.iter().zip(counts) {
        out.gaps[*at].detail = compact(json!({
            "dropped_trade_rows": n,
            "from_conn_id": from.conn_id,
            "to_conn_id": to.conn_id,
        }));
    }
    Ok(out)
}

/// The output files of one date under the lake root, written as `.tmp`.
struct Out<'a> {
    root: &'a Path,
    venue: &'a str,
    date: &'a str,
    parser_ver: i32,
    write: WriteSettings,
    disk_check: Option<DiskCheck>,
    pushed: u64,
    open: BTreeMap<String, (FileWriter, u64, Option<i64>, Option<i64>)>,
    done: Vec<BuiltFile>,
}

impl Out<'_> {
    fn path(&self, table: Table, market: &str, channel: &str, name: &str) -> String {
        let v = self.venue;
        let d = self.date;
        match table {
            Table::Gap => format!("crypto/l1/gap/venue={v}/date={d}/{name}"),
            Table::Instrument => {
                format!("crypto/l1/instrument/venue={v}/market={market}/date={d}/{name}")
            }
            t => format!(
                "crypto/l1/{}/venue={v}/market={market}/channel={channel}/date={d}/{name}",
                t.name()
            ),
        }
    }

    fn file(&self, path: &str) -> PathBuf {
        self.root.join(tmp_path(path))
    }

    fn push<R: L1Row>(
        &mut self,
        table: Table,
        path: String,
        market: &str,
        channel: &str,
        rows: &[R],
        update_ids: impl Fn(&R) -> Option<i64>,
    ) -> Result<(), BuildError> {
        if !self.open.contains_key(&path) {
            if let Some(DiskCheck(check)) = &self.disk_check {
                check().map_err(BuildError::Disk)?;
            }
            let file = self.file(&path);
            if let Some(dir) = file.parent() {
                crate::ro::create_dirs_synced(dir)?;
            }
            let w = FileWriter::create(&file, table, self.parser_ver, self.write)?;
            self.open.insert(path.clone(), (w, 0, None, None));
        }
        let common = Common {
            venue: self.venue,
            market,
            channel,
            parser_ver: self.parser_ver,
        };
        let schema = table.schema();
        let Some((w, n, first, last)) = self.open.get_mut(&path) else {
            return Err(BuildError::Defect(format!("{path} is not open")));
        };
        for r in rows {
            let c = cells(r, &common, schema).map_err(BuildError::Defect)?;
            w.push(&c)?;
            *n += 1;
            // Final review F6: the collector writes to the same disk, so
            // the floor is checked while a file grows too.
            self.pushed += 1;
            if self.pushed.is_multiple_of(DISK_CHECK_ROWS) {
                if let Some(DiskCheck(check)) = &self.disk_check {
                    check().map_err(BuildError::Disk)?;
                }
            }
            if let Some(u) = update_ids(r) {
                first.get_or_insert(u);
                *last = Some(u);
            }
        }
        Ok(())
    }

    fn push_batch(
        &mut self,
        topic: &Topic,
        small: bool,
        h: usize,
        batch: Batch,
    ) -> Result<(), BuildError> {
        let name = if small {
            "day.parquet".to_string()
        } else {
            format!("hour={h:02}.parquet")
        };
        let (m, c) = (topic.market.as_str(), topic.channel.as_str());
        match batch {
            Batch::Book(rows) => {
                let path = self.path(Table::BookMsg, m, c, &name);
                self.push(Table::BookMsg, path, m, c, &rows, |r| {
                    if r.kind == 2 { None } else { r.update_id }
                })
            }
            Batch::Trade(rows) => {
                let path = self.path(Table::Trade, m, c, &name);
                self.push(Table::Trade, path, m, c, &rows, |_| None)
            }
            Batch::Ticker(rows) => {
                let path = self.path(Table::Ticker, m, c, &name);
                self.push(Table::Ticker, path, m, c, &rows, |_| None)
            }
        }
    }

    fn close_all(&mut self, tasks: &Recorder) -> Result<(), BuildError> {
        self.close_except(None, tasks)
    }

    /// Closes every open file but those of `keep`'s `(market, channel)`.
    /// An error fails the file's task.
    fn close_except(&mut self, keep: Option<&Topic>, tasks: &Recorder) -> Result<(), BuildError> {
        let kept = keep.map(|t| format!("/market={}/channel={}/date=", t.market, t.channel));
        let (stay, close): (BTreeMap<_, _>, BTreeMap<_, _>) = std::mem::take(&mut self.open)
            .into_iter()
            .partition(|(path, _)| kept.as_ref().is_some_and(|k| path.contains(k.as_str())));
        self.open = stay;
        for (path, (w, rows, first, last)) in close {
            let table = w.table();
            let extra = if table == Table::BookMsg {
                let s = |v: Option<i64>| v.map(|x| x.to_string()).unwrap_or_default();
                vec![
                    ("first_update_id".to_string(), s(first)),
                    ("last_update_id".to_string(), s(last)),
                ]
            } else {
                Vec::new()
            };
            w.finish(extra)
                .inspect_err(|_| tasks.fail(task_of_table(table)))?;
            self.done.push(BuiltFile { path, table, rows });
        }
        Ok(())
    }
}

/// The task that writes a table.
pub(crate) fn task_of_table(t: Table) -> Task {
    match t {
        Table::Instrument => Task::ScaleUnits,
        Table::BookMsg => Task::CheckpointState,
        Table::Trade => Task::DedupEvents,
        Table::Ticker => Task::SparseUpdate,
        Table::Gap => Task::CommitGaps,
    }
}

/// The content facts of a date, summed over its topics (ADR-046).
#[derive(Default)]
struct Facts {
    unattributed: u64,
    dup_rows: u64,
    crossed: u64,
    trade_px: BTreeMap<(String, String), TradePx>,
    max_rows_held: u64,
}

/// Adds one topic's gap rows and facts to the date's.
fn account_topic(ctx: &Ctx, topic: &Topic, t: TopicOut, gaps: &mut Vec<GapRow>, facts: &mut Facts) {
    facts.max_rows_held = facts.max_rows_held.max(t.max_held);
    facts.unattributed += t.unattributed_drops;
    facts.dup_rows += t.dup_rows;
    facts.crossed += t.crossed;
    if ctx.venue.channel_kind(&topic.channel) == Some(ChannelKind::Trade) {
        facts.trade_px.insert(
            (topic.market.clone(), topic.symbol.clone()),
            TradePx::of(t.trade_px),
        );
    }
    let mut g = t.gaps;
    gaps.append(&mut g);
}

/// The task that builds the table of a channel.
fn task_of(channel: &str) -> Option<Task> {
    match channel.split('.').next() {
        Some("orderbook") => Some(Task::CheckpointState),
        Some("publicTrade") => Some(Task::DedupEvents),
        Some("tickers") => Some(Task::SparseUpdate),
        _ => None,
    }
}

/// Builds `d` into `.tmp` files below `root` (the lake root of `fs`).
/// On an error the task it happened in is failed in `settings.tasks`, when
/// it happened in one (not, for example, in the first pass over the files);
/// `commit_gaps` stays entered for the commit.
pub fn build_date(
    root: &Path,
    fs: &dyn Fs,
    venue: &dyn Venue,
    d: &str,
    settings: &Settings,
) -> Result<Built, BuildError> {
    match build_with(root, fs, venue, d, settings, false) {
        Err(BuildError::OldTrade) => {
            // From the start: the same `.tmp` files are written again.
            settings.tasks.begin(Job::Archiver);
            build_with(root, fs, venue, d, settings, true)
        }
        built => built,
    }
}

fn build_with(
    root: &Path,
    fs: &dyn Fs,
    venue: &dyn Venue,
    d: &str,
    settings: &Settings,
    all_ids: bool,
) -> Result<Built, BuildError> {
    let (prev, cur) = inputs(fs, venue.name(), d)?;
    let day_start = date_start(d).ok_or_else(|| BuildError::Defect(format!("date {d}")))?;
    let files: Vec<L0File> = prev.iter().chain(cur.iter()).cloned().collect();
    let pass1 = Pass1::scan(fs, &files)?;
    let mut carriers: BTreeMap<Topic, Vec<ConnKey>> = BTreeMap::new();
    for (c, i) in &pass1.conns {
        for t in i.topics.keys() {
            carriers.entry(t.clone()).or_default().push(c.clone());
        }
    }
    let markets: BTreeSet<String> = files
        .iter()
        .filter_map(|f| f.topic().map(|t| t.market))
        .collect();
    let tasks = &settings.tasks;
    tasks.enter(Task::ScaleUnits);
    let mut instruments = BTreeMap::new();
    for m in &markets {
        let all = responses(fs, venue, d, m)?;
        for fd in [prev_date(d).unwrap_or_default(), d.to_string()] {
            instruments.insert((m.clone(), fd.clone()), window(&all, &fd));
        }
    }
    tasks.leave();
    let ctx = Ctx {
        venue,
        date: d.to_string(),
        day_start,
        pass1,
        carriers,
        instruments,
        all_ids,
    };
    // Topics with records in the files of D or D−1 (contract 3.5).
    let topics: BTreeSet<Topic> = files
        .iter()
        .filter(|f| f.records > 0)
        .filter_map(L0File::topic)
        .collect();
    let ends = note_ends(&ctx, &topics);
    let down = if topics.is_empty() {
        last_topics(fs, venue.name(), d)?.into_keys().collect()
    } else {
        topics.clone()
    };
    let mut gaps = note_and_reconnect_rows(&ctx, &down, &files);
    let has_topic = |files: &[L0File]| files.iter().any(|f| f.records > 0 && f.topic().is_some());
    // A date before without any L0 file is unknown, not an outage.
    if has_topic(&cur) && !prev.is_empty() && !has_topic(&prev) {
        let last = last_topics(fs, venue.name(), d)?;
        let rows = long_outage_rows(&ctx, &last, &gaps);
        gaps.extend(rows);
    }
    let out = Out {
        root,
        venue: venue.name(),
        date: d,
        parser_ver: venue.parser_ver(),
        write: settings.write,
        disk_check: settings.disk_check.clone(),
        pushed: 0,
        open: BTreeMap::new(),
        done: Vec::new(),
    };
    let mut facts = Facts::default();
    let order: Vec<&Topic> = topics
        .iter()
        .filter(|t| t.channel != "instruments")
        .collect();
    let no_ends = Vec::new();
    let writer = Writer {
        turns: Mutex::new(Turns {
            out,
            released: Vec::new(),
            failed: Vec::new(),
        }),
        moved: Condvar::new(),
    };
    // R6: up to `threads` topics are replayed at once. Each writes its
    // hours as they are complete, after the topics before it in the same
    // files (ADR-048), so every file stays in symbol order.
    let n = settings.threads.max(1);
    for (c, chunk) in order.chunks(n).enumerate() {
        {
            let mut g = writer.lock()?;
            g.released = vec![0; chunk.len()];
            g.failed = vec![false; chunk.len()];
        }
        let results: Vec<Result<TopicOut, BuildError>> = std::thread::scope(|sc| {
            let handles: Vec<_> = chunk
                .iter()
                .enumerate()
                .map(|(k, topic)| {
                    let tfiles: Vec<&L0File> = files
                        .iter()
                        .filter(|f| f.topic().as_ref() == Some(*topic))
                        .collect();
                    let ends = ends.get(*topic).unwrap_or(&no_ends);
                    let ctx = &ctx;
                    let mut slot = Slot {
                        w: &writer,
                        k,
                        after: (0..k)
                            .filter(|&j| {
                                (&chunk[j].market, &chunk[j].channel)
                                    == (&topic.market, &topic.channel)
                            })
                            .collect(),
                        topic,
                        small: settings.small_channels.contains(&topic.channel),
                        hold: settings.hold_date,
                        waiting: BTreeMap::new(),
                        done: false,
                    };
                    sc.spawn(move || {
                        let replay = || {
                            let t = replay_topic(fs, ctx, topic, &tfiles, ends, &mut slot)?;
                            slot.finish()?;
                            Ok(t)
                        };
                        match task_of(&topic.channel) {
                            Some(task) => tasks.part(task, replay),
                            None => replay(),
                        }
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|h| {
                    h.join().unwrap_or_else(|_| {
                        Err(BuildError::Defect("a replay thread panicked".into()))
                    })
                })
                .collect()
        });
        for (topic, t) in chunk.iter().zip(results) {
            account_topic(&ctx, topic, t?, &mut gaps, &mut facts);
        }
        // The files of a (market, channel) are complete once its last topic
        // is: only the next chunk's first topic may still write to its own.
        let next = order.get((c + 1) * n).copied();
        writer.lock()?.out.close_except(next, tasks)?;
        let left = order.get((c + 1) * n..).unwrap_or(&[]);
        for t in chunk {
            if let Some(task) = task_of(&t.channel)
                && !left.iter().any(|l| task_of(&l.channel) == Some(task))
            {
                tasks.finish(task);
            }
        }
    }
    let mut out = writer
        .turns
        .into_inner()
        .map_err(|_| BuildError::Defect("a replay thread panicked while writing".into()))?
        .out;
    out.close_all(tasks)?;
    // Also a channel with no topic on this date.
    for task in [Task::CheckpointState, Task::DedupEvents, Task::SparseUpdate] {
        tasks.finish(task);
    }
    // Instruments of the date.
    tasks.enter(Task::ScaleUnits);
    for m in &markets {
        let mut rows = Vec::new();
        let topic = Topic {
            market: m.clone(),
            channel: "instruments".into(),
            symbol: "_all".into(),
        };
        for f in cur
            .iter()
            .filter(|f| matches!(&f.kind, FileKind::Instruments { market } if market == m))
        {
            for_each_record(fs, f, |rec_no, _, r| {
                let lineage = lin(f, rec_no, &r);
                if r.src != Src::Rest {
                    gaps.push(parse_error(
                        &topic,
                        &lineage,
                        r.recv_ns,
                        "not a REST record",
                    ));
                    return;
                }
                match venue.parse_instruments(m, &r.payload, r.recv_ns) {
                    Ok(list) => {
                        for i in list {
                            rows.push(InstrumentRow {
                                symbol: i.symbol,
                                recv_ns: r.recv_ns,
                                venue_ts_ns: i.venue_ts_ns,
                                status: i.status,
                                tick_size: i.tick_size,
                                lot_size: i.lot_size,
                                px_exp: i64::from(i.px_exp),
                                qty_exp: i64::from(i.qty_exp),
                                contract_type: i.contract_type,
                                settle_coin: i.settle_coin,
                                lineage: lineage.clone(),
                            });
                        }
                    }
                    Err(e) => gaps.push(parse_error(&topic, &lineage, r.recv_ns, &e.reason)),
                }
            })?;
        }
        if !rows.is_empty() {
            rows.sort_by(|a, b| a.sort_key().cmp(&b.sort_key()));
            let path = out.path(Table::Instrument, m, "instruments", "day.parquet");
            out.push(Table::Instrument, path, m, "instruments", &rows, |_| None)?;
        }
    }
    out.close_all(tasks)?;
    tasks.finish(Task::ScaleUnits);
    tasks.enter(Task::CommitGaps);
    // The gap file, always, last (spec D2, D7).
    gaps.sort_by(|a, b| a.sort_key().cmp(&b.sort_key()));
    for w in gaps.windows(2) {
        if w[0].key() == w[1].key() {
            return Err(BuildError::Defect(format!(
                "two gap rows with key {:?}",
                w[0].key()
            )));
        }
    }
    let mut by_kind: BTreeMap<String, u64> = BTreeMap::new();
    for g in &gaps {
        *by_kind.entry(g.kind.to_string()).or_default() += 1;
    }
    let path = out.path(Table::Gap, "", "", "day.parquet");
    let file = out.file(&path);
    if let Some(dir) = file.parent() {
        crate::ro::create_dirs_synced(dir)?;
    }
    let w = FileWriter::create(&file, Table::Gap, venue.parser_ver(), settings.write)?;
    out.open.insert(path.clone(), (w, 0, None, None));
    out.push(Table::Gap, path, "", "", &gaps, |_| None)?;
    out.close_all(tasks)?;
    let mut l0_bytes_by_channel: BTreeMap<String, u64> = BTreeMap::new();
    for f in &cur {
        let c = f
            .topic()
            .map_or_else(|| SESSION_CHANNEL.to_string(), |t| t.channel);
        *l0_bytes_by_channel.entry(c).or_default() += f.bytes;
    }
    let mut done = out.done;
    let gap_at = done.iter().position(|f| f.table == Table::Gap);
    let gap_file = gap_at.map(|i| done.remove(i));
    done.sort_by(|a, b| a.path.cmp(&b.path));
    done.extend(gap_file);
    Ok(Built {
        date: d.to_string(),
        files: done,
        gap_rows_by_kind: by_kind,
        unattributed_trade_drops: facts.unattributed,
        l0_bytes: cur.iter().map(|f| f.bytes).sum(),
        l0_bytes_by_channel,
        trade_dup_rows: facts.dup_rows,
        crossed_book_rows: facts.crossed,
        trade_px: facts.trade_px,
        max_rows_held: facts.max_rows_held,
    })
}
