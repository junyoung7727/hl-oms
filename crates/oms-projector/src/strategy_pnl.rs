//! The result of each strategy, in quote units: price, funding and fee.
//!
//! It is computed from the journal, outside the OMS, and no order decision
//! reads it (the recommendation of U-07). The parts of all strategies and
//! of [`UNATTRIBUTED`] add up to the result of the account.
//!
//! | part | rule |
//! |---|---|
//! | price | average-cost result ([`crate::pnl`]) of the strategy's own fills, realised and unrealised at the reference price |
//! | fee | the fees of its own fills, as a loss |
//! | funding | the account's payment × its signed position ÷ the sum of all positions, both at the settlement time |
//!
//! - Fills without an order of ours and position changes by the venue
//!   belong to [`UNATTRIBUTED`].
//! - An adjustment is a trade at the reference price of that moment, so
//!   moving a quantity from one book to another keeps the total. Without a
//!   price yet, the quantity counts from the first one.
//! - Funding with no position left to share by belongs to [`UNATTRIBUTED`].
//! - The venue settles the net position only: what a long and a short of
//!   two strategies would have paid each other at a net of 0 is not seen.
//!
//! The values are floats: they are observations, never inputs to a
//! decision. Quantities are kept exact (`i128` in units of 1e-8).

use crate::pnl::Pnl;
use std::collections::BTreeMap;

/// The label of what no strategy owns.
pub const UNATTRIBUTED: &str = "unattributed";

/// Trades older than this before the newest one are no longer needed to
/// find a position at a settlement time: 24 h, three settlements.
const KEEP_US: u64 = 24 * 3600 * 1_000_000;

#[derive(Clone, Debug, Default)]
struct Book {
    /// Realises price differences only: fees and funding are kept apart.
    pnl: Pnl,
    fee: f64,
    funding: f64,
}

#[derive(Clone, Debug, Default)]
struct Instrument {
    /// By strategy.
    books: BTreeMap<String, Book>,
    /// Recent trades: venue time, strategy, signed quantity.
    trades: Vec<(u64, String, i128)>,
}

/// The parts of one strategy; each adds to its result.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Parts {
    /// `None`: a position whose value is not known yet (no reference price).
    pub price: Option<f64>,
    pub funding: f64,
    pub fee: f64,
}

#[derive(Clone, Debug, Default)]
pub struct StrategyPnl {
    instruments: BTreeMap<String, Instrument>,
}

impl Instrument {
    fn note(&mut self, strategy: &str, qty: i128, venue_ts: u64) {
        self.trades.push((venue_ts, strategy.to_string(), qty));
        // Dropped in batches: one pass per 1024 trades.
        if self.trades.len().is_multiple_of(1024) {
            let newest = self.trades.iter().map(|t| t.0).max().unwrap_or(0);
            self.trades.retain(|t| t.0 + KEEP_US >= newest);
        }
    }

    /// The positions at `at`: now, less the trades made after it.
    fn positions_at(&self, at: u64) -> BTreeMap<String, i128> {
        let mut pos: BTreeMap<String, i128> = self
            .books
            .iter()
            .map(|(s, b)| (s.clone(), b.pnl.pos))
            .collect();
        for (ts, strategy, qty) in &self.trades {
            if *ts > at {
                *pos.entry(strategy.clone()).or_default() -= qty;
            }
        }
        pos
    }
}

impl StrategyPnl {
    fn at(&mut self, instrument: &str) -> &mut Instrument {
        self.instruments.entry(instrument.to_string()).or_default()
    }

    /// A trade of `qty` (signed: buy positive) at `px`, paying `fee`.
    pub fn trade(
        &mut self,
        strategy: &str,
        instrument: &str,
        qty: i128,
        px: f64,
        fee: f64,
        venue_ts: u64,
    ) {
        let i = self.at(instrument);
        let b = i.books.entry(strategy.to_string()).or_default();
        b.pnl.trade(qty, px, 0.0);
        b.fee += fee;
        i.note(strategy, qty, venue_ts);
    }

    /// An adjustment of `qty`, at `mark` when a reference price is known.
    pub fn adjust(&mut self, strategy: &str, instrument: &str, qty: i128, mark: Option<f64>) {
        let b = self
            .at(instrument)
            .books
            .entry(strategy.to_string())
            .or_default();
        match mark {
            Some(px) => b.pnl.trade(qty, px, 0.0),
            None => b.pnl.shift(qty),
        }
    }

    /// The reference price of `instrument`: a position that has no price
    /// yet counts from here.
    pub fn mark(&mut self, instrument: &str, px: f64) {
        if let Some(i) = self.instruments.get_mut(instrument) {
            for b in i.books.values_mut() {
                if b.pnl.pos != 0 && b.pnl.avg.is_none() {
                    b.pnl.avg = Some(px);
                }
            }
        }
    }

    /// Funding settled at `venue_ts`: `paid` is positive when the account
    /// pays.
    pub fn funding(&mut self, instrument: &str, paid: f64, venue_ts: u64) {
        let i = self.at(instrument);
        let pos = i.positions_at(venue_ts);
        let total: i128 = pos.values().sum();
        if total == 0 {
            i.books.entry(UNATTRIBUTED.to_string()).or_default().funding += paid;
            return;
        }
        for (strategy, p) in pos {
            if p != 0 {
                i.books.entry(strategy).or_default().funding += paid * (p as f64 / total as f64);
            }
        }
    }

    /// The parts of every strategy with a book; `mark` gives the reference
    /// price of an instrument.
    pub fn totals(&self, mark: impl Fn(&str) -> Option<f64>) -> BTreeMap<String, Parts> {
        let mut out: BTreeMap<String, Parts> = BTreeMap::new();
        for (name, i) in &self.instruments {
            let px = mark(name);
            for (strategy, b) in &i.books {
                let e = out.entry(strategy.clone()).or_insert(Parts {
                    price: Some(0.0),
                    ..Parts::default()
                });
                let open = match px {
                    Some(px) => b.pnl.upnl(px),
                    None => (b.pnl.pos == 0).then_some(0.0),
                };
                e.price = e.price.zip(open).map(|(sum, u)| sum + b.pnl.realized + u);
                e.funding -= b.funding;
                e.fee -= b.fee;
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_trades_are_dropped_and_those_of_a_day_are_kept() {
        let mut p = StrategyPnl::default();
        let hour = KEEP_US / 24;
        // One trade a minute for 60 days: each buys 1.
        for n in 1..=86_400u64 {
            p.trade("a", "X", 1, 1.0, 0.0, n * hour / 60);
        }
        let i = &p.instruments["X"];
        assert!(i.trades.len() < 1440 + 1024, "{}", i.trades.len());
        // The position 23 h before the last trade.
        let at = 86_400 * hour / 60 - 23 * hour;
        assert_eq!(i.positions_at(at)["a"], 86_400 - 23 * 60);
    }
}
