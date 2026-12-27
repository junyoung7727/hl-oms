//! The drawdown limit of the account (C-MARGIN, ADR-055).
//!
//! The peak is the highest account value recorded, and the floor is the peak
//! less the allowed drawdown. Exposure is capped so that losing
//! `assumed_loss_bps` of all of it ends at the floor and not below it. How
//! far the account can fall is then decided when an order is accepted, not
//! after the loss, when the OMS can only stop new risk.

use crate::config::DrawdownPolicy;
use crate::core::Core;
use crate::exposure::Exposure;
use crate::ids::InstrumentId;
use crate::input::MarginReport;
use crate::model::Peak;
use crate::num::{Amount, Px, SCALE, SQty};
use serde::Serialize;

/// 100 % in basis points.
const WHOLE_BPS: i128 = 10_000;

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
}

/// `core.margin.drawdown` of `status`: what a strategy sizes with and what
/// the operator compares with the venue. The leverage limit is another one:
/// a strategy takes the smaller of the two.
#[derive(Clone, Debug, Serialize)]
pub struct DrawdownView<'a> {
    pub peak: &'a Peak,
    pub floor: Amount,
    /// The account value of the newest report less what was lost since. A
    /// gain since then waits for the next report.
    pub account_value: Amount,
    /// The most exposure the account may carry at `account_value`.
    pub exposure_limit: Exposure,
}

impl Core {
    /// `None` without the rule, and before the first report under it.
    pub fn drawdown_view(&self) -> Option<DrawdownView<'_>> {
        let policy = self.config.policy.margin.as_ref()?.drawdown.as_ref()?;
        let peak = self.margin.peak.as_ref()?;
        let report = self.margin.report.as_ref()?;
        // The peak does not rise while the rule is off. When it comes on
        // again, the report at hand can be above it.
        let highest = peak.value.max(report.account_value);
        let lost = self.margin.change_since_report.0.min(0);
        let account_value = Amount(report.account_value.0.saturating_add(lost));
        Some(DrawdownView {
            peak,
            floor: policy.floor(highest),
            account_value,
            exposure_limit: policy.exposure_limit(highest, account_value),
        })
    }

    /// `qty` (buys positive) was traded at `px` for `fee`: against the
    /// reference price that is a gain or a loss at once.
    pub(crate) fn note_trade(&mut self, instrument: &InstrumentId, qty: SQty, px: Px, fee: Amount) {
        let reference = self.ref_px.get(instrument).map_or(px, |r| r.px);
        self.note_change(qty, px, reference, fee);
    }

    /// The reference price is about to become `px`.
    pub(crate) fn note_reference_price(&mut self, instrument: &InstrumentId, px: Px) {
        let Some(old) = self.ref_px.get(instrument).map(|r| r.px) else {
            return;
        };
        let pos = self.account_book(instrument).pos;
        self.note_change(pos, old, px, Amount(0));
    }

    /// `qty` went from `from` to `to`, and `cost` was paid. Rounded down.
    fn note_change(&mut self, qty: SQty, from: Px, to: Px, cost: Amount) {
        let margin = self.config.policy.margin.as_ref();
        if margin.is_none_or(|m| m.drawdown.is_none()) {
            return;
        }
        let gain = i128::from(qty.0) * (i128::from(to.0) - i128::from(from.0));
        let change = i128::from(self.margin.change_since_report.0)
            + gain.div_euclid(i128::from(SCALE))
            - i128::from(cost.0);
        let (low, high) = (i128::from(i64::MIN), i128::from(i64::MAX));
        let change = i64::try_from(change.clamp(low, high)).unwrap_or(i64::MIN);
        self.margin.change_since_report = Amount(change);
    }

    /// The floor, when the account value of `r` is at or below it.
    pub(crate) fn floor_reached(&self, r: &MarginReport) -> Option<Amount> {
        let policy = self.config.policy.margin.as_ref()?.drawdown.as_ref()?;
        let floor = policy.floor(self.margin.peak.as_ref()?.value);
        (r.account_value <= floor).then_some(floor)
    }
}
