//! The drawdown limit of the account (C-MARGIN, ADR-055).
//!
//! The peak is the highest account value recorded, and the floor is the peak
//! less the allowed drawdown. Exposure is capped so that losing
//! `assumed_loss_bps` of all of it ends at the floor and not below it. How
//! far the account can fall is then decided when an order is accepted, not
//! after the loss, when the OMS can only stop new risk.

use crate::config::DrawdownPolicy;
use crate::core::Core;
use crate::exposure::{Exposure, Reach};
use crate::ids::{InstrumentId, Ts};
use crate::input::MarginReport;
use crate::model::Peak;
use crate::num::{Amount, Px, SCALE, SQty};
use serde::Serialize;

/// 100 % in basis points.
const WHOLE_BPS: i128 = 10_000;
/// One second of record time.
const SECOND: Ts = 1_000_000;

impl DrawdownPolicy {
    /// The account value at which the allowed drawdown from `peak` is used
    /// up, rounded up to the next 1e-8: the safe side.
    pub fn floor(&self, peak: Amount) -> Amount {
        let kept_bps = (WHOLE_BPS - i128::from(self.max_bps)).max(0);
        let floor = (i128::from(peak.0) * kept_bps + WHOLE_BPS - 1).div_euclid(WHOLE_BPS);
        // At most the peak itself, so it fits.
        Amount(i64::try_from(floor).unwrap_or(peak.0))
    }

    /// (account value − floor) ÷ assumed loss, zero at the floor and below
    /// it. Rounded down to 1e-16 quote, the unit exposure is counted in, so
    /// comparing an exposure with it is exact.
    pub fn exposure_limit(&self, peak: Amount, account_value: Amount) -> Exposure {
        let room = i128::from(account_value.0) - i128::from(self.floor(peak).0);
        let limit = room.max(0) * i128::from(SCALE) * WHOLE_BPS;
        Exposure(limit / i128::from(self.assumed_loss_bps.max(1)))
    }

    /// How much of the exposure limit `reach` uses. The assumed loss starts
    /// at the reference price, but an order priced through it can fill at
    /// its limit and lose the difference at once. That loss uses as much of
    /// the limit as the exposure that would lose it: loss ÷ assumed loss,
    /// rounded up. `None` when it does not fit.
    pub(crate) fn used(&self, reach: &Reach) -> Option<i128> {
        let assumed = i128::from(self.assumed_loss_bps.max(1));
        let crossing = reach
            .crossing
            .checked_mul(WHOLE_BPS)?
            .checked_add(assumed - 1)?
            / assumed;
        reach.exposure.checked_add(crossing)
    }
}

/// `core.margin.drawdown` of `status`: what a strategy sizes with and what
/// the operator compares with the venue. The leverage limit is another one:
/// a strategy takes the smaller of the two.
#[derive(Clone, Debug, Serialize)]
pub struct DrawdownView<'a> {
    pub peak: &'a Peak,
    pub floor: Amount,
    /// The account value of the newest report less the largest loss from any
    /// moment since it was asked for. A gain waits for the next report.
    pub account_value: Amount,
    /// The most exposure the account may carry at `account_value`. An order
    /// priced through the market uses more of it: see `DrawdownPolicy::used`.
    pub exposure_limit: Exposure,
}

impl Core {
    /// `None` without the rule, and until a report asked for under the
    /// policy in force has arrived.
    pub fn drawdown_view(&self) -> Option<DrawdownView<'_>> {
        let policy = self.config.policy.margin.as_ref()?.drawdown.as_ref()?;
        let since = self.margin.drawdown_since?;
        let report = self.margin.report.as_ref()?;
        let peak = self.margin.peak.as_ref()?;
        if report.queried_at < since {
            return None;
        }
        // The largest loss from any moment since the query to now. Not the
        // net change: reference prices come seconds late, so a gain among
        // the changes can be in the report already.
        let lost = self.margin.changes.values().fold(0, |lost: i128, c| {
            (lost + i128::from(c.net.0)).min(i128::from(c.worst.0))
        });
        let account_value = to_amount(i128::from(report.account_value.0) + lost);
        Some(DrawdownView {
            peak,
            floor: policy.floor(peak.value),
            account_value,
            exposure_limit: policy.exposure_limit(peak.value, account_value),
        })
    }

    /// `qty` (buys positive) was traded at `px` for `fee`. Worse than the
    /// reference price is a loss at once. Better than it is not counted: the
    /// fill can be older than the report, which then has the gain in it.
    pub(crate) fn note_trade(
        &mut self,
        at: Ts,
        instrument: &InstrumentId,
        qty: SQty,
        px: Px,
        fee: Amount,
    ) {
        let reference = self.ref_px.get(instrument).map_or(px, |r| r.px);
        self.note_change(at, (gain(qty, px, reference) - i128::from(fee.0)).min(0));
    }

    /// The reference price is about to become `px`.
    pub(crate) fn note_reference_price(&mut self, at: Ts, instrument: &InstrumentId, px: Px) {
        let Some(old) = self.ref_px.get(instrument).map(|r| r.px) else {
            return;
        };
        let pos = self.account_book(instrument).pos;
        self.note_change(at, gain(pos, old, px));
    }

    fn note_change(&mut self, at: Ts, change: i128) {
        let Some(policy) = self.config.policy.margin.as_ref() else {
            return;
        };
        if policy.drawdown.is_none() || change == 0 {
            return;
        }
        // A report asked for before `oldest` is not fresh, and nothing is
        // judged with it. So the map stays small without reports, too.
        let oldest = at.saturating_sub(policy.margin_max_age_us) / SECOND;
        let changes = &mut self.margin.changes;
        changes.retain(|second, _| *second >= oldest);
        let c = changes.entry(at / SECOND).or_default();
        c.net = to_amount(i128::from(c.net.0) + change);
        c.worst = to_amount((i128::from(c.worst.0) + change).min(0));
    }

    /// A report asked for at `queried_at` has every change before that in
    /// it. What happened while the answer was on its way is kept. A loss in
    /// the second of the query is kept as well, and so counts twice until
    /// the next report: the safe side.
    pub(crate) fn drop_changes_before(&mut self, queried_at: Ts) {
        let asked_in = queried_at / SECOND;
        self.margin.changes.retain(|second, _| *second >= asked_in);
    }

    /// The floor, when the account value of `r` is at or below it.
    pub(crate) fn floor_reached(&self, r: &MarginReport) -> Option<Amount> {
        let policy = self.config.policy.margin.as_ref()?.drawdown.as_ref()?;
        let floor = policy.floor(self.margin.peak.as_ref()?.value);
        (r.account_value <= floor).then_some(floor)
    }
}

/// What `qty` gains when its price goes from `from` to `to`, rounded down.
fn gain(qty: SQty, from: Px, to: Px) -> i128 {
    let gain = i128::from(qty.0) * (i128::from(to.0) - i128::from(from.0));
    gain.div_euclid(i128::from(SCALE))
}

/// The nearest amount there is.
fn to_amount(value: i128) -> Amount {
    let value = value.clamp(i128::from(i64::MIN), i128::from(i64::MAX));
    Amount(i64::try_from(value).unwrap_or(i64::MIN))
}
