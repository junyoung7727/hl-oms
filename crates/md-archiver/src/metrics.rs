//! The content metrics of each built date (ADR-046), pushed to the loopback
//! VictoriaMetrics with `POST /api/v1/import/prometheus` when the run has
//! `--vm`. After a date is committed, its facts (rows per table, gap rows
//! per kind, de-duplicated rows, L0 bytes per channel, the trade price
//! range per symbol, crossed book states) are pushed with the sample
//! timestamp at the end of that UTC date (`date + 1 day − 1 ms`) and no
//! date label, so each series is one line over the days. At the end of the
//! run, at the run's time: how far L1 is built and how many day-sealed
//! dates have no L1.
//!
//! A date batch VictoriaMetrics does not take waits in a file beside the
//! run's lock (`pending_path`); every run with `--vm` pushes those first,
//! byte for byte, and keeps the ones still not taken.
//!
//! Time: the per-date timestamps come from the date, not from a clock, so a
//! re-run (a waiting batch, `--rebuild`) pushes the same samples. The
//! end-of-run samples take the run's `now_ns` (the wall clock unless
//! `--now-ns`); a step back of the wall clock moves them back by as much.
//! The retry bound uses the steady clock.
//!
//! obs-push's `vm_line` writes the JSON lines of `/api/v1/import` and runs
//! a tokio sender thread; a one-shot batch run posts the text format with
//! one blocking request per batch instead, as `daily-job-alert` does.

use std::collections::BTreeMap;
use std::fmt::Display;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

pub use lake_dag::push::{IMPORT_PATH, Retry, Vm, push};
use md_lake::time::{DAY_NS, date, date_start};
use serde_json::Value;

use crate::build::Built;
use crate::table::Table;

/// A label value of the text format: backslash, double quote and line
/// feed escaped (symbols and channels come from L0 paths).
pub fn label_value(v: &str) -> String {
    v.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
}

/// The lines of one batch, all with one timestamp (ms).
struct Lines {
    venue: String,
    ms: i64,
    out: String,
}

impl Lines {
    fn new(venue: &str, ms: i64) -> Self {
        Self {
            venue: label_value(venue),
            ms,
            out: String::new(),
        }
    }

    fn add(&mut self, name: &str, labels: &[(&str, &str)], v: impl Display) {
        let mut l = format!("venue=\"{}\"", self.venue);
        for (k, x) in labels {
            l.push_str(&format!(",{k}=\"{}\"", label_value(x)));
        }
        self.out
            .push_str(&format!("{name}{{{l}}} {v} {}\n", self.ms));
    }
}

/// The start of `d` in ns; `None` unless `d` is a date as written
/// (`date_start` alone takes month 13).
fn start_ns(d: &str) -> Option<i64> {
    date_start(d).filter(|s| date(*s) == d)
}

/// The end of `d` in ms: the sample timestamp of the date's metrics
/// (`date + 1 day − 1 ms`, still inside the date).
pub fn date_end_ms(d: &str) -> Option<i64> {
    Some((start_ns(d)? + DAY_NS) / 1_000_000 - 1)
}

/// The gap kinds of the vendored contract (the enum of the `kind` column).
fn gap_kinds() -> Vec<String> {
    let v: Value = serde_json::from_str(Table::Gap.contract_json()).unwrap_or_default();
    v["columns"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| c["name"] == "kind")
        .flat_map(|c| c["enum"].as_array().into_iter().flatten())
        .filter_map(|k| k.as_str().map(str::to_string))
        .collect()
}

/// Trade prices of one symbol over a date, as decimals.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TradePx {
    pub trades: u64,
    pub min: f64,
    pub max: f64,
    pub median: f64,
}

impl TradePx {
    /// Of the prices of the date's rows (any order); `trades` 0 when empty.
    pub fn of(mut px: Vec<f64>) -> TradePx {
        px.retain(|p| p.is_finite());
        if px.is_empty() {
            return TradePx::default();
        }
        px.sort_by(f64::total_cmp);
        let n = px.len();
        TradePx {
            trades: n as u64,
            min: px[0],
            max: px[n - 1],
            median: (px[(n - 1) / 2] + px[n / 2]) / 2.0,
        }
    }

    /// `(max − min) / median × 10 000`; `None` without trades or with a
    /// median that is not positive.
    pub fn range_bp(&self) -> Option<f64> {
        let r = (self.max - self.min) / self.median * 10_000.0;
        (self.trades > 0 && self.median > 0.0 && r.is_finite()).then_some(r)
    }
}

/// The metrics of one committed date, at the end of the date; `None` for
/// a date that is not a date.
pub fn date_lines(venue: &str, b: &Built) -> Option<String> {
    let mut l = Lines::new(venue, date_end_ms(&b.date)?);
    let mut rows: BTreeMap<Table, u64> = Table::ALL.iter().map(|t| (*t, 0)).collect();
    for f in &b.files {
        *rows.entry(f.table).or_default() += f.rows;
    }
    for (t, n) in &rows {
        l.add("lake_l1_rows", &[("table", t.name())], n);
    }
    // Every kind of the contract, 0 included: a kind that stops shows 0.
    let mut gaps: BTreeMap<String, u64> = gap_kinds().into_iter().map(|k| (k, 0)).collect();
    for (k, n) in &b.gap_rows_by_kind {
        gaps.insert(k.clone(), *n);
    }
    for (k, n) in &gaps {
        l.add("lake_l1_gap_rows", &[("kind", k)], n);
    }
    for t in Table::ALL {
        let n = if t == Table::Trade {
            b.trade_dup_rows
        } else {
            0
        };
        l.add("lake_l1_dup_rows", &[("table", t.name())], n);
    }
    l.add(
        "lake_l1_unattributed_trade_drops",
        &[],
        b.unattributed_trade_drops,
    );
    for (c, n) in &b.l0_bytes_by_channel {
        l.add("lake_l0_date_bytes", &[("channel", c)], n);
    }
    for ((market, symbol), px) in &b.trade_px {
        let labels = [("market", market.as_str()), ("symbol", symbol.as_str())];
        l.add("lake_l1_trades", &labels, px.trades);
        if let Some(r) = px.range_bp() {
            l.add("lake_l1_trade_px_range_bp", &labels, r);
        }
    }
    l.add("lake_l1_crossed_book_rows", &[], b.crossed_book_rows);
    Some(l.out)
}

/// The end-of-run metrics at `now_ns`: the end of the newest date with L1
/// (unix s, 00:00 UTC of the day after; left out when no date has L1) and
/// the dates day-sealed but without L1 (`sealed_unbuilt`).
pub fn run_lines(
    venue: &str,
    newest_l1: Option<&str>,
    sealed_unbuilt: usize,
    now_ns: i64,
) -> String {
    let mut l = Lines::new(venue, now_ns.div_euclid(1_000_000));
    if let Some(s) = newest_l1.and_then(start_ns) {
        l.add(
            "lake_l1_built_through_ts",
            &[],
            (s + DAY_NS) / 1_000_000_000,
        );
    }
    l.add("lake_archiver_waiting_dates", &[], sealed_unbuilt);
    l.out
}

/// The date batches VictoriaMetrics did not take, beside the run's lock
/// (not part of the lake contract); the next run with `--vm` pushes them
/// first.
pub fn pending_path(lake: &Path, venue: &str) -> PathBuf {
    lake.join(format!("crypto/l1/.md-archiver-{venue}.metrics-pending"))
}

/// The line before each batch of the pending file, then the date.
const PENDING_HEAD: &str = "# md-archiver date ";
/// The pending file's name for the task results (ADR-051), after any date.
pub const PENDING_TASKS: &str = "tasks";

/// The batches of the pending file by date; none without the file. A file
/// that is not such batches is an error, and is left as it is.
pub fn read_pending(path: &Path) -> Result<BTreeMap<String, String>, String> {
    let text = match fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    let bad = || format!("{} is not md-archiver's date batches", path.display());
    let mut out: BTreeMap<String, String> = BTreeMap::new();
    let mut at: Option<String> = None;
    for line in text.split_inclusive('\n') {
        if !line.ends_with('\n') {
            return Err(bad());
        }
        if let Some(d) = line.strip_prefix(PENDING_HEAD) {
            let d = d.trim_end_matches('\n');
            if (d != PENDING_TASKS && date_end_ms(d).is_none()) || out.contains_key(d) {
                return Err(bad());
            }
            out.insert(d.to_string(), String::new());
            at = Some(d.to_string());
        } else {
            let body = at.as_ref().and_then(|d| out.get_mut(d)).ok_or_else(bad)?;
            body.push_str(line);
        }
    }
    Ok(out)
}

/// Replaces the pending file with `pending` (a `.tmp` file, fsynced, then
/// renamed, as a commit); no batch left removes the file.
pub fn write_pending(path: &Path, pending: &BTreeMap<String, String>) -> io::Result<()> {
    if pending.is_empty() {
        return match fs::remove_file(path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        };
    }
    let mut text = String::new();
    for (d, body) in pending {
        text.push_str(&format!("{PENDING_HEAD}{d}\n{body}"));
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    let mut f = fs::File::create(&tmp)?;
    f.write_all(text.as_bytes())?;
    f.sync_all()?;
    fs::rename(&tmp, path)?;
    match path.parent() {
        Some(dir) => fs::File::open(dir)?.sync_all(),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn label_values_are_escaped() {
        assert_eq!(label_value(r#"a"b\c"#), r#"a\"b\\c"#);
        assert_eq!(label_value("a\nb"), "a\\nb");
        let mut l = Lines::new("by\"bit", 5);
        l.add("m", &[("symbol", "X\"Y")], 1);
        assert_eq!(l.out, "m{venue=\"by\\\"bit\",symbol=\"X\\\"Y\"} 1 5\n");
    }

    #[test]
    fn the_date_ends_one_ms_before_the_next_day() {
        assert_eq!(date_end_ms("1970-01-01"), Some(86_399_999));
        assert_eq!(date_end_ms("2026-01-05"), Some(1_767_657_599_999));
        assert_eq!(date_end_ms("2026-13-01"), None);
    }

    #[test]
    fn every_contract_gap_kind_is_known() {
        let k = gap_kinds();
        assert_eq!(k.len(), 11, "{k:?}");
        assert!(k.iter().any(|x| x == "parse_error"));
    }

    #[test]
    fn the_price_range_is_over_the_median() {
        let p = TradePx::of(vec![101.0, 99.0, 100.0, f64::NAN]);
        assert_eq!((p.trades, p.min, p.max, p.median), (3, 99.0, 101.0, 100.0));
        assert_eq!(p.range_bp(), Some(200.0));
        assert_eq!(TradePx::of(vec![1.0, 3.0]).median, 2.0);
        assert_eq!(TradePx::of(Vec::new()).range_bp(), None);
        assert_eq!(TradePx::of(vec![0.0]).range_bp(), None);
    }
}
