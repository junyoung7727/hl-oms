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
use crate::input::MarginReport;
use crate::model::Peak;
use crate::num::{Amount, SCALE};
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
/// the operator compares with the venue.
#[derive(Clone, Debug, Serialize)]
pub struct DrawdownView<'a> {
    pub peak: &'a Peak,
    pub floor: Amount,
    /// The most exposure the account may carry, by the newest report.
    pub exposure_limit: Exposure,
}

impl Core {
    /// `None` without the rule, and before the first report under it.
    pub fn drawdown_view(&self) -> Option<DrawdownView<'_>> {
        let policy = self.config.policy.margin.as_ref()?.drawdown.as_ref()?;
        let peak = self.margin.peak.as_ref()?;
        let report = self.margin.report.as_ref()?;
        Some(DrawdownView {
            peak,
            floor: policy.floor(peak.value),
            exposure_limit: policy.exposure_limit(peak.value, report.account_value),
        })
    }

    /// The floor, when the account value of `r` is at or below it.
    pub(crate) fn floor_reached(&self, r: &MarginReport) -> Option<Amount> {
        let policy = self.config.policy.margin.as_ref()?.drawdown.as_ref()?;
        let floor = policy.floor(self.margin.peak.as_ref()?.value);
        (r.account_value <= floor).then_some(floor)
    }
}
