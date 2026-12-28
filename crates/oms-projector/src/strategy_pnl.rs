//! The result of each strategy, in quote units: price, funding and fee.
//!
//! It is computed from the journal, outside the OMS, and no order decision
//! reads it (the recommendation of U-07). The parts of all strategies and
//! of [`UNATTRIBUTED`] add up to the result of the account.
//!
//! | part | rule |
//! |---|---|
//! | price | average-cost result ([`crate::pnl`]) of the strategy's own fills, realised and unrealised at the reference price (else at the last trade) |
//! | fee | the fees of its own fills, as a loss |
//! | funding | the account's payment × its signed position ÷ the sum of all positions, both at the settlement time |
//!
//! - Fills without an order of ours and position changes by the venue
//!   belong to [`UNATTRIBUTED`].
//! - An adjustment is a trade at the reference price of that moment. When
//!   the adjustment just before it on the instrument, at most 10 minutes
//!   earlier, is the opposite one of another book, the two are a transfer:
//!   the second gets the price of the first and the total does not change.
//!   The journal does not link the two: a transfer in unequal parts, or with
//!   another adjustment between its halves, is not recognised, and a lone
//!   correction can be taken for a half. The total is then off by the
//!   quantity × the price move between the two.
//! - Without a reference price the last trade gives the price. With neither,
//!   an adjusted quantity counts from the first price seen.
//! - Funding with no position left to share by belongs to [`UNATTRIBUTED`].
//!   A position found and adjusted in after the settlement is one of these:
//!   it was in no book at that time.
//! - The venue settles the net position only: what a long and a short of
//!   two strategies would have paid each other at a net of 0 is not seen.
//!
//! The values are floats: they are observations, never inputs to a
//! decision. Quantities are kept exact (`i128` in units of 1e-8).

use crate::pnl::Pnl;
use oms_core::num::SCALE;
use std::collections::BTreeMap;

/// The label of what no strategy owns.
pub const UNATTRIBUTED: &str = "unattributed";

/// The longest time between the two halves of a transfer: 10 minutes, for
/// an operator who types both commands.
const TRANSFER_US: u64 = 600 * 1_000_000;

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
    /// Recent trades and adjustments: time, strategy, signed quantity.
    trades: Vec<(u64, String, i128)>,
    /// The last adjustment, unless it completed a transfer: time, strategy,
    /// signed quantity, price.
    half: Option<(u64, String, i128, f64)>,
    /// The price of the last trade or the first reference price.
    last_px: Option<f64>,
}

/// The parts of one strategy; each adds to its result.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Parts {
    pub price: f64,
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
        i.last_px = Some(px);
        i.note(strategy, qty, venue_ts);
    }

    /// An adjustment of `qty` recorded at `at`; `mark` is the reference
    /// price, when one is known.
    pub fn adjust(
        &mut self,
        strategy: &str,
        instrument: &str,
        qty: i128,
        mark: Option<f64>,
        at: u64,
    ) {
        let i = self.at(instrument);
        let first = i
            .half
            .take()
            .filter(|h| h.1 != strategy && h.2 == -qty && at.saturating_sub(h.0) <= TRANSFER_US);
        let px = match &first {
            Some(h) => Some(h.3),
            None => mark.or(i.last_px),
        };
        let b = i.books.entry(strategy.to_string()).or_default();
        match px {
            Some(px) => b.pnl.trade(qty, px, 0.0),
            None => b.pnl.shift(qty),
        }
        if let (None, Some(px)) = (first, px) {
            i.half = Some((at, strategy.to_string(), qty, px));
        }
        i.note(strategy, qty, at);
    }

    /// The reference price of `instrument`: a position that has no price
    /// yet counts from here.
    pub fn mark(&mut self, instrument: &str, px: f64) {
        if let Some(i) = self.instruments.get_mut(instrument) {
            i.last_px.get_or_insert(px);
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

    /// The value of each book: (strategy, instrument, signed quantity ×
    /// price), 0 once it is closed. Without any price it is left out.
    pub fn notionals(&self, mark: impl Fn(&str) -> Option<f64>) -> Vec<(&str, &str, f64)> {
        let mut out = Vec::new();
        for (name, i) in &self.instruments {
            let Some(px) = mark(name).or(i.last_px) else { continue };
            for (strategy, b) in &i.books {
                out.push((strategy.as_str(), name.as_str(), b.pnl.pos as f64 / SCALE as f64 * px));
            }
        }
        out
    }

    /// The parts of every strategy with a book; `mark` gives the reference
    /// price of an instrument.
    pub fn totals(&self, mark: impl Fn(&str) -> Option<f64>) -> BTreeMap<String, Parts> {
        let mut out: BTreeMap<String, Parts> = BTreeMap::new();
        for (name, i) in &self.instruments {
            let px = mark(name).or(i.last_px);
            for (strategy, b) in &i.books {
                let e = out.entry(strategy.clone()).or_default();
                // No price at all: nothing has been won or lost yet.
                let open = px.and_then(|px| b.pnl.upnl(px)).unwrap_or(0.0);
                e.price += b.pnl.realized + open;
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

    #[test]
    fn only_an_equal_and_unused_half_gives_its_price() {
        let mut p = StrategyPnl::default();
        let at = |p: &mut StrategyPnl, s: &str, qty: i128, px: f64| {
            p.adjust(s, "X", qty, Some(px), 0);
            p.instruments["X"].books[s].pnl.avg
        };
        at(&mut p, "a", -2, 100.0);
        assert_eq!(at(&mut p, "b", 1, 200.0), Some(200.0), "another quantity");
        at(&mut p, "a", -3, 100.0);
        assert_eq!(at(&mut p, "c", 3, 200.0), Some(100.0), "a transfer");
        assert_eq!(at(&mut p, "d", 3, 200.0), Some(200.0), "its half is used");
    }
}
