//! The drawdown limit of the account (C-MARGIN, ADR-055). Expected values
//! are literals worked out by hand, not derived from the implementation.
//!
//! The account of most tests: peak 1000, allowed drawdown 25 % (floor 750),
//! assumed loss 60 %. With the account value at the peak the exposure limit
//! is 250 ÷ 0.6 = 416.66….

#![allow(clippy::unwrap_used)]

mod common;
use common::*;
use oms_core::num::SCALE;
use oms_core::*;
use proptest::prelude::*;

const LIMIT: DrawdownPolicy = DrawdownPolicy {
    max_bps: 2_500,
    assumed_loss_bps: 6_000,
};

/// The drawdown limit is on, and the daily loss is out of reach, so that no
/// other rule latches REDUCING first.
fn cfg(drawdown: Option<DrawdownPolicy>) -> CoreConfig {
    let mut cfg = config_with_margin();
    let margin = cfg.policy.margin.as_mut().unwrap();
    margin.daily_loss_bps = u32::MAX;
    margin.drawdown = drawdown;
    cfg
}

/// The account of the module text, reference price of X 100.
fn at_peak_1000() -> H {
    let mut h = H::ready_with(cfg(Some(LIMIT)));
    h.report_margin("1000");
    h.ref_price("X", "100");
    h
}

fn names(out: &Output) -> Vec<&'static str> {
    out.events.iter().map(Event::name).collect()
}

fn peak(h: &H) -> Option<(Amount, BaseSetBy)> {
    h.core.margin.peak.as_ref().map(|p| (p.value, p.set_by))
}

fn rule(h: &H) -> Option<RuleId> {
    h.core.margin.reducing.as_ref().map(|r| r.rule)
}

fn op(h: &mut H, cmd: OperatorCmd) -> Output {
    h.inp(Input::Operator(cmd))
}

fn set_peak(h: &mut H, value: &str, note: &str) -> Output {
    let (value, note) = (amt(value), note.into());
    op(h, OperatorCmd::SetPeak { value, note })
}

fn clear_reduce(h: &mut H) -> Output {
    op(h, OperatorCmd::ClearReduce { note: "ok".into() })
}

/// The refusal text of an operator command that changed nothing.
fn refused(out: &Output) -> &str {
    assert_eq!(out.events, vec![], "a refused command changed the state");
    match &out.reply {
        Some(Reply::Operator(Err(text))) => text,
        other => panic!("the command was not refused: {other:?}"),
    }
}

// ---- the exposure limit -----------------------------------------------------

/// 4.166 at 100 is 416.6, under 416.66…; the next step, 4.167, is over it.
/// Leverage would allow 2000. The same on the sell side.
#[test]
fn an_order_past_the_drawdown_limit_is_rejected_and_one_under_it_is_accepted() {
    for side in [Side::Buy, Side::Sell] {
        let mut h = at_peak_1000();
        assert_eq!(
            h.reject("a", "k1", side, "4.167", "100"),
            vec![RejectReason::AccountDrawdown]
        );
        assert_eq!(h.core.holds(None), vec![]);
        h.accept("a", "k2", side, "4.166", "100");
        // The limit is the account's: another strategy has nothing left.
        assert_eq!(
            h.reject("b", "k3", side, "0.1", "100"),
            vec![RejectReason::AccountDrawdown]
        );
    }
}

/// Assumed loss 50 %: 250 ÷ 0.5 = 500, and an order of exactly 500 passes.
#[test]
fn an_order_exactly_at_the_drawdown_limit_is_accepted() {
    let mut h = H::ready_with(cfg(Some(DrawdownPolicy {
        assumed_loss_bps: 5_000,
        ..LIMIT
    })));
    h.report_margin("1000");
    h.ref_price("X", "100");
    assert_eq!(
        h.reject("a", "k1", Side::Buy, "5.001", "100"),
        vec![RejectReason::AccountDrawdown]
    );
    h.accept("a", "k2", Side::Buy, "5", "100");
}

/// After a loss of 10 %: 150 ÷ 0.6 = 250.
#[test]
fn the_limit_shrinks_with_the_account_value() {
    let mut h = at_peak_1000();
    h.report_margin("900");
    assert_eq!(
        h.reject("a", "k1", Side::Buy, "2.501", "100"),
        vec![RejectReason::AccountDrawdown]
    );
    h.accept("a", "k2", Side::Buy, "2.5", "100");
}

/// A position opened under the limit is over it after a loss. It may be
/// reduced by a plain order and by a reduce-only one, and not added to.
#[test]
fn over_the_limit_after_a_loss_only_orders_that_raise_exposure_are_refused() {
    let mut h = at_peak_1000();
    h.long("a", "k1", "4");
    h.report_margin("850");
    assert_eq!(
        h.reject("a", "k2", Side::Buy, "0.1", "100"),
        vec![RejectReason::AccountDrawdown]
    );
    h.accept("a", "k3", Side::Sell, "1", "100");
    let flagged = h.reduce_only_req("a", "k4", Side::Sell, "3", "100");
    assert!(matches!(
        h.new_order(flagged),
        NewOrderReply::Accepted { .. }
    ));
}

/// An order priced through the market can fill at its limit and lose the
/// difference at once. A buy at 105 with the reference price at 100 uses
/// 105 + 5 ÷ 0.6 = 113.33… per unit, a sell at 95 uses 100 + 5 ÷ 0.6 =
/// 108.33…, of 416.66….
#[test]
fn an_order_priced_through_the_market_uses_more_of_the_limit() {
    for (side, limit, over, under) in [
        (Side::Buy, "105", "3.677", "3.676"),
        (Side::Sell, "95", "3.847", "3.846"),
    ] {
        let mut h = at_peak_1000();
        assert_eq!(
            h.reject("a", "k1", side, over, limit),
            vec![RejectReason::AccountDrawdown]
        );
        h.accept("a", "k2", side, under, limit);
        // It counts while it rests, too: 0.1 at 100 would fit without it.
        assert_eq!(
            h.reject("a", "k3", side, "0.1", "100"),
            vec![RejectReason::AccountDrawdown]
        );
    }
    // One that rests behind the market gains nothing by it.
    let mut h = at_peak_1000();
    assert_eq!(
        h.reject("a", "k1", Side::Buy, "4.167", "90"),
        vec![RejectReason::AccountDrawdown]
    );
    // Getting out through the market is not held up, over the limit or not.
    let mut h = at_peak_1000();
    trade(&mut h, "k1", Side::Buy, "4", "100");
    h.report_margin("850");
    h.accept("a", "k2", Side::Sell, "4", "95");
}

/// Leverage stays a limit of its own, and is the reason when both are past.
#[test]
fn the_leverage_limit_still_applies_beside_the_drawdown_limit() {
    let mut c = cfg(Some(LIMIT));
    c.policy.margin.as_mut().unwrap().max_account_leverage = Ratio(SCALE / 10);
    let mut h = H::ready_with(c);
    h.report_margin("1000");
    h.ref_price("X", "100");
    for (key, qty) in [("k1", "1.001"), ("k2", "5")] {
        assert_eq!(
            h.reject("a", key, Side::Buy, qty, "100"),
            vec![RejectReason::AccountLeverage]
        );
    }
}

/// A policy that turns the rule on finds a fresh report but no peak: there
/// is no floor to judge with, so plain orders wait for the next report.
#[test]
fn without_a_peak_a_plain_order_is_refused_until_the_next_report() {
    let mut h = H::ready_with(cfg(None));
    h.report_margin("1000");
    h.ref_price("X", "100");
    assert_eq!(peak(&h), None);
    h.inp(Input::Config(Box::new(CoreConfig {
        version: 2,
        ..cfg(Some(LIMIT))
    })));
    assert_eq!(
        h.reject("a", "k1", Side::Buy, "1", "100"),
        vec![RejectReason::MarginUnavailable]
    );
    h.report_margin("1000");
    h.accept("a", "k2", Side::Buy, "1", "100");
}

proptest! {
    /// What the rule promises, whatever the numbers: with an accepted order
    /// counted in full, losing the assumed share of all exposure leaves the
    /// account at or above the floor.
    #[test]
    fn the_assumed_loss_on_all_accepted_exposure_ends_at_or_above_the_floor(
        peak in 100_000i64..200_000,
        value_bps in 7_501i64..=10_000,
        qtys in proptest::collection::vec(1i64..3_000, 1..8),
        assumed_loss_bps in 100u32..=10_000,
    ) {
        let mut h = H::ready_with(cfg(Some(DrawdownPolicy { assumed_loss_bps, ..LIMIT })));
        // Cents, in units of 1e-8.
        let (peak, cent) = (peak * SCALE / 100, SCALE / 100);
        let value = peak / 10_000 * value_bps;
        for v in [peak, value] {
            h.report_margin(&Amount(v / cent * cent).to_string());
        }
        h.ref_price("X", "100");
        let mut exposure = 0i128;
        for (i, qty) in qtys.iter().enumerate() {
            let r = h.req("a", &format!("k{i}"), Side::Buy, &Qty(qty * SCALE / 1000).to_string(), "100");
            if matches!(h.new_order(r), NewOrderReply::Accepted { .. }) {
                // Quote units of 1e-8: qty/1000 × 100.
                exposure += i128::from(qty * SCALE / 10);
            }
        }
        let p = i128::from(h.core.margin.peak.as_ref().unwrap().value.0);
        let v = i128::from(h.core.margin.report.as_ref().unwrap().account_value.0);
        let after_loss = v * 10_000 - exposure * i128::from(assumed_loss_bps);
        prop_assert!(after_loss >= p * 7_500, "{after_loss} < {}", p * 7_500);
    }
}

// ---- between two reports ------------------------------------------------------

/// `side` of `qty` at `price`, ordered and filled at once.
fn trade(h: &mut H, key: &str, side: Side, qty: &str, price: &str) {
    let id = h.accept("a", key, side, qty, price);
    h.placed_open(id, key);
    h.fill(id, key, qty, price);
}

/// The report still says 1000 while the price falls from 100 to 90. 4 are
/// held, so 40 are lost: 960 − 750 = 210, and 210 ÷ 0.6 = 350 is less than
/// the 360 already held. Before the loss was counted, the fall itself made
/// room for more buying.
#[test]
fn a_fall_between_two_reports_makes_no_room_for_more_buying() {
    let mut h = at_peak_1000();
    trade(&mut h, "k1", Side::Buy, "4", "100");
    h.ref_price("X", "90");
    assert_eq!(
        h.core.drawdown_view().unwrap().account_value,
        amt("960"),
        "4 × 10 lost"
    );
    assert_eq!(
        h.reject("a", "k2", Side::Buy, "0.2", "90"),
        vec![RejectReason::AccountDrawdown]
    );
    // The next report has the loss in it: it is not counted twice.
    h.advance(SEC);
    h.report_margin("960");
    assert_eq!(h.core.drawdown_view().unwrap().account_value, amt("960"));
}

/// Answers the margin query asked at `asked`.
fn answer(h: &mut H, asked: Ts, value: &str) {
    h.margin_seq += 1;
    h.margin_report(h.session, h.margin_seq, asked, value);
}

/// The query is asked, the price falls, and the answer still says 1000: the
/// loss of 40 is not in it. A report asked for after the fall has it.
#[test]
fn a_loss_while_the_report_is_on_its_way_is_kept() {
    let value = |h: &H| h.core.drawdown_view().unwrap().account_value;
    let mut h = at_peak_1000();
    trade(&mut h, "k1", Side::Buy, "4", "100");
    let asked = h.now;
    h.advance(SEC);
    h.ref_price("X", "90");
    h.advance(SEC);
    answer(&mut h, asked, "1000");
    assert_eq!(value(&h), amt("960"));
    assert_eq!(
        h.reject("a", "k2", Side::Buy, "0.2", "90"),
        vec![RejectReason::AccountDrawdown]
    );
    h.advance(SEC);
    let asked = h.now;
    answer(&mut h, asked, "960");
    assert_eq!(value(&h), amt("960"));
}

/// Up 40, the query, and down 40, all in one second. The report has the gain
/// in it, so the gain must not cancel the loss.
#[test]
fn a_gain_the_report_has_in_it_does_not_hide_a_later_loss() {
    let value = |h: &H| h.core.drawdown_view().unwrap().account_value;
    let mut h = at_peak_1000();
    trade(&mut h, "k1", Side::Buy, "4", "100");
    h.advance(SEC - h.now % SEC);
    h.ref_price("X", "110");
    let asked = h.now;
    h.ref_price("X", "100");
    assert_eq!(asked / SEC, h.now / SEC);
    answer(&mut h, asked, "1040");
    assert_eq!(value(&h), amt("1000"));

    // The report has the rise to 110 in it, and the reference price comes
    // 2 s later: the gain of 40 is not counted again. Then the price falls
    // back: 1000 − 780 = 220, and 220 ÷ 0.6 = 366.67.
    let mut h = at_peak_1000();
    trade(&mut h, "k1", Side::Buy, "4", "100");
    h.report_margin("1040");
    for price in ["110", "100"] {
        h.advance(2 * SEC);
        h.ref_price("X", price);
    }
    assert_eq!(value(&h), amt("1000"));
    assert_eq!(
        h.reject("a", "k2", Side::Buy, "0.1", "100"),
        vec![RejectReason::AccountDrawdown]
    );

    // A loss of 10, then a sale of 1 at 115 with the reference price at 105.
    // The fill can be older than the report: its gain of 10 is not set
    // against the loss.
    let mut h = at_peak_1000();
    trade(&mut h, "k1", Side::Sell, "2", "100");
    h.ref_price("X", "105");
    trade(&mut h, "k2", Side::Sell, "1", "115");
    assert_eq!(value(&h), amt("990"));
}

/// Without reports the changes of the last 30 s are kept and no more: an
/// older report is not fresh. The 30 s touch 31 calendar seconds.
#[test]
fn changes_do_not_pile_up_while_no_report_arrives() {
    let mut h = at_peak_1000();
    trade(&mut h, "k1", Side::Buy, "1", "100");
    for i in 0..60 {
        h.advance(SEC);
        h.ref_price("X", if i % 2 == 0 { "99" } else { "100" });
    }
    assert_eq!(h.core.margin.changes.len(), 31);
}

/// A short loses when the price rises, and a gain waits for the report.
#[test]
fn a_short_loses_on_a_rise_and_a_gain_gives_no_room() {
    let mut h = at_peak_1000();
    trade(&mut h, "k1", Side::Sell, "2", "100");
    let value = |h: &H| h.core.drawdown_view().unwrap().account_value;
    h.ref_price("X", "110");
    assert_eq!(value(&h), amt("980"));
    h.ref_price("X", "80");
    assert_eq!(value(&h), amt("1000"));
}

/// Bought 2 at 105 for a fee of 1 while the reference price is 100: 11 are
/// lost at once. The same for a fill that is not ours, and for a position
/// the venue took away at 95.
#[test]
fn a_trade_worse_than_the_reference_price_and_its_fee_are_a_loss() {
    let value = |h: &H| h.core.drawdown_view().unwrap().account_value;
    let fill = |h: &H, order_id| FillIn {
        key: fkey("t1"),
        order_id,
        venue_oid: Some(void("v1")),
        instrument: iid("X"),
        side: Side::Buy,
        qty: q("2"),
        px: px("105"),
        fee: amt("1"),
        venue_ts: h.now,
        is_maker: None,
        recv_ns: None,
    };
    let mut h = at_peak_1000();
    let id = h.accept("a", "k1", Side::Buy, "2", "105");
    h.placed_open(id, "v1");
    let ours = fill(&h, Some(id));
    h.venue(VenueInput::Fill(ours));
    assert_eq!(value(&h), amt("989"));

    let mut h = at_peak_1000();
    let by_hand = fill(&h, None);
    h.venue(VenueInput::Fill(by_hand));
    assert_eq!(h.core.stats.external_fills, 1);
    assert_eq!(value(&h), amt("989"));

    let mut h = at_peak_1000();
    trade(&mut h, "k1", Side::Buy, "2", "100");
    h.venue(VenueInput::PositionChange(VenuePositionChangeIn {
        key: fkey("adl"),
        kind: VenueChangeKind::Adl,
        instrument: iid("X"),
        qty: sq("-2"),
        px: px("95"),
        venue_ts: h.now,
    }));
    assert_eq!(value(&h), amt("990"));
}

proptest! {
    /// The promise again, now with the price moving between orders, limits
    /// above the reference price, and reports that arrive after the price
    /// has moved on. The account value is worked out here from cash and
    /// position. Whenever a buy is accepted and filled at its limit, losing
    /// the assumed share of what is then held ends at or above the floor.
    #[test]
    fn the_promise_holds_while_the_price_moves_between_reports(
        steps in proptest::collection::vec(
            (50i64..=150, 1i64..3_000, 0i64..=20, any::<bool>(), 0u64..2_000_000),
            1..10,
        ),
    ) {
        let mut h = at_peak_1000();
        // Units: cash and value in 1/1000 of a quote unit, qty in 1/1000.
        let (mut cash, mut pos, mut last, mut top) = (1_000_000i64, 0i64, 100i64, 1_000_000i64);
        for (i, (price, qty, through, report, wait)) in steps.iter().enumerate() {
            let (asked, value) = (h.now, cash + pos * last);
            h.advance(*wait);
            h.ref_price("X", &price.to_string());
            last = *price;
            if *report {
                answer(&mut h, asked, &Amount(value * SCALE / 1000).to_string());
                top = top.max(value);
            }
            let limit = price + through;
            let (key, text) = (format!("k{i}"), Qty(qty * SCALE / 1000).to_string());
            let r = h.req("a", &key, Side::Buy, &text, &limit.to_string());
            if let NewOrderReply::Accepted { order_id } = h.new_order(r) {
                h.placed_open(order_id, &key);
                h.fill(order_id, &key, &text, &limit.to_string());
                cash -= limit * qty;
                pos += qty;
                let after_loss = (cash + pos * price) * 10 - pos * price * 6;
                prop_assert!(after_loss * 4 >= top * 30, "step {i}: {after_loss}");
            }
        }
    }
}

// ---- the peak ---------------------------------------------------------------

/// The peak follows the account value up and never down.
#[test]
fn the_peak_rises_with_the_reports_and_does_not_fall() {
    let mut h = H::ready_with(cfg(Some(LIMIT)));
    let out = h.report_margin("1000");
    assert_eq!(
        names(&out),
        vec!["margin_reported", "day_base_set", "peak_set"]
    );
    for (value, events, expected) in [
        ("1000", vec!["margin_reported"], "1000"),
        ("999.99", vec!["margin_reported"], "1000"),
        ("1000.01", vec!["margin_reported", "peak_set"], "1000.01"),
        ("900", vec!["margin_reported"], "1000.01"),
    ] {
        assert_eq!(names(&h.report_margin(value)), events, "{value}");
        assert_eq!(peak(&h), Some((amt(expected), BaseSetBy::Report)));
    }
}

/// The rule was off while the account grew from 1000 to 2000 and then lost.
/// When it comes on again the losses since the last report are not known, so
/// plain orders wait for a report asked for after that. It sets the peak to
/// 2000: 500 ÷ 0.6 = 833.33….
#[test]
fn a_rule_turned_on_again_waits_for_a_report_asked_for_after_that() {
    let mut h = at_peak_1000();
    trade(&mut h, "k0", Side::Buy, "1", "100");
    h.ref_price("X", "99");
    // A new configuration with the same margin policy changes nothing.
    h.inp(Input::Config(Box::new(CoreConfig {
        version: 2,
        ..cfg(Some(LIMIT))
    })));
    assert_eq!(h.core.drawdown_view().unwrap().account_value, amt("999"));
    h.inp(Input::Config(Box::new(CoreConfig {
        version: 3,
        ..cfg(None)
    })));
    assert!(h.core.margin.changes.is_empty());
    trade(&mut h, "k01", Side::Sell, "1", "99");
    h.ref_price("X", "100");
    h.report_margin("2000");
    let asked = h.now;
    h.inp(Input::Config(Box::new(CoreConfig {
        version: 4,
        ..cfg(Some(LIMIT))
    })));
    assert_eq!(peak(&h), Some((amt("1000"), BaseSetBy::Report)));
    for key in ["k1", "k2"] {
        assert_eq!(
            h.reject("a", key, Side::Buy, "1", "100"),
            vec![RejectReason::MarginUnavailable]
        );
        answer(&mut h, asked, "2000");
    }
    h.report_margin("2000");
    assert_eq!(
        h.reject("a", "k3", Side::Buy, "8.334", "100"),
        vec![RejectReason::AccountDrawdown]
    );
    h.accept("a", "k4", Side::Buy, "8.333", "100");
}

/// An account that is not funded yet has no peak, and does not latch.
#[test]
fn an_empty_account_sets_no_peak_and_does_not_latch() {
    let mut h = H::ready_with(cfg(Some(LIMIT)));
    h.report_margin("0");
    h.report_margin("0");
    assert_eq!((peak(&h), rule(&h)), (None, None));
    h.report_margin("10");
    assert_eq!(peak(&h), Some((amt("10"), BaseSetBy::Report)));
}

/// Without the rule nothing is recorded, and neither the policy nor the
/// state writes a key: journals and snapshots keep their bytes.
#[test]
fn without_the_rule_there_is_no_peak_and_no_new_bytes() {
    let mut h = H::ready_with(cfg(None));
    h.report_margin("1000");
    h.ref_price("X", "100");
    trade(&mut h, "k1", Side::Buy, "1", "100");
    h.report_margin("1");
    h.ref_price("X", "90");
    assert_eq!((peak(&h), rule(&h)), (None, None));
    let text = serde_json::to_string(&(&h.log, &h.core)).unwrap();
    for key in ["peak", "drawdown", "changes"] {
        assert!(!text.contains(key), "{key}");
    }
    let out = set_peak(&mut h, "1000", "n");
    assert!(refused(&out).starts_with("drawdown_off"));
}

// ---- REDUCING ---------------------------------------------------------------

/// Peak 1000: 750.01 does not latch and 750 does. The resting plain order is
/// cancelled in the same input.
#[test]
fn at_the_floor_the_account_enters_reducing_and_above_it_not() {
    let mut h = at_peak_1000();
    let bid = h.accept("a", "k1", Side::Buy, "1", "90");
    h.placed_open(bid, "v1");
    assert_eq!(names(&h.report_margin("750.01")), vec!["margin_reported"]);
    let out = h.report_margin("750");
    assert_eq!(
        out.events[1..3],
        [
            Event::ReducingEntered {
                rule: RuleId::Drawdown,
                detail: "account value 750 is at or below the floor 750, \
                         2500 bps below the peak 1000"
                    .into(),
            },
            Event::CancelRequested {
                order_id: bid,
                by: Actor::Rule(RuleId::Drawdown),
            },
        ]
    );
}

/// The floor is rounded up: 75 % of 0.00000001 is 0.0000000075, and the
/// floor is the whole 0.00000001.
#[test]
fn the_floor_is_rounded_to_the_safe_side() {
    assert_eq!(LIMIT.floor(Amount(1)), Amount(1));
    assert_eq!(LIMIT.floor(Amount(10)), Amount(8));
    assert_eq!(LIMIT.floor(Amount(11)), Amount(9));
    // The largest amount does not overflow, nor does the limit from it.
    let max = Amount(i64::MAX);
    assert_eq!(LIMIT.floor(max), Amount(6_917_529_027_641_081_856));
    assert!(LIMIT.exposure_limit(max, max).0 > i128::from(i64::MAX));
}

/// `clear-reduce` does not release an account at its floor: the person
/// accepts the drawdown with `set-peak` first. The daily loss, which the
/// release does re-base, latched here first.
#[test]
fn clear_reduce_is_refused_at_the_floor_until_the_peak_is_set() {
    let mut c = cfg(Some(LIMIT));
    c.policy.margin.as_mut().unwrap().daily_loss_bps = 1_000;
    let mut h = H::ready_with(c);
    h.report_margin("1000");
    h.report_margin("750");
    assert_eq!(rule(&h), Some(RuleId::DailyLoss));
    let out = clear_reduce(&mut h);
    assert!(refused(&out).starts_with("drawdown_active"));

    // 960 × 0.75 = 720: 750 is above the new floor.
    let out = set_peak(&mut h, "960", "go on with a smaller account");
    assert_eq!(
        out.events,
        vec![Event::PeakSet {
            value: amt("960"),
            set_by: BaseSetBy::Operator,
        }]
    );
    assert_eq!(rule(&h), Some(RuleId::DailyLoss), "set-peak released it");
    clear_reduce(&mut h);
    assert_eq!(rule(&h), None);
    h.report_margin("750");
    assert_eq!(rule(&h), None, "the released drawdown latched again");
    h.report_margin("720");
    assert_eq!(rule(&h), Some(RuleId::Drawdown));
}

/// A recovery above the floor is enough for `clear-reduce`.
#[test]
fn clear_reduce_is_taken_again_above_the_floor() {
    let mut h = at_peak_1000();
    h.report_margin("700");
    h.report_margin("751");
    assert_eq!(rule(&h), Some(RuleId::Drawdown));
    clear_reduce(&mut h);
    assert_eq!(rule(&h), None);
    assert_eq!(peak(&h), Some((amt("1000"), BaseSetBy::Report)));
}

#[test]
fn set_peak_is_refused_without_a_fresh_report_a_usable_value_or_a_note() {
    let mut h = at_peak_1000();
    h.report_margin("900");
    for (value, note, code) in [
        ("899.99", "n", "peak_too_low"),
        ("0", "n", "peak_too_low"),
        ("900", " ", "note_required"),
    ] {
        let out = set_peak(&mut h, value, note);
        assert!(refused(&out).starts_with(code), "{value} {note:?}");
    }
    assert_eq!(set_peak(&mut h, "900", "n").events.len(), 1);
    // A negative account value does not let a peak of zero in.
    h.report_margin("-5");
    let out = set_peak(&mut h, "0", "n");
    assert!(refused(&out).starts_with("peak_too_low"));
    h.advance(31 * SEC);
    let out = set_peak(&mut h, "950", "n");
    assert!(refused(&out).starts_with("margin_unavailable"));
}

// ---- status, configuration, journal -----------------------------------------

/// What a strategy sizes with.
#[test]
fn status_shows_the_peak_the_floor_and_the_exposure_limit() {
    let mut h = at_peak_1000();
    h.report_margin("990");
    let view = serde_json::to_value(h.core.margin_view(h.now).unwrap()).unwrap();
    assert_eq!(
        view["drawdown"],
        serde_json::json!({
            "peak": {"value": "1000", "set_by": "report"},
            "floor": "750",
            "account_value": "990",
            "exposure_limit": "400",
        })
    );
    h.report_margin("740");
    let view = serde_json::to_value(h.core.margin_view(h.now).unwrap()).unwrap();
    assert_eq!(view["drawdown"]["exposure_limit"], "0");
}

#[test]
fn both_values_are_required_and_bounded() {
    let read = |text: &str| serde_json::from_str::<Policy>(text);
    for missing in [r#"{"max_bps":2500}"#, r#"{"assumed_loss_bps":6000}"#] {
        assert!(read(&format!(r#"{{"margin":{{"drawdown":{missing}}}}}"#)).is_err());
    }
    for (max_bps, assumed_loss_bps, ok) in [
        (1, 1, true),
        (9_999, 10_000, true),
        (0, 6_000, false),
        (10_000, 6_000, false),
        (2_500, 0, false),
        (2_500, 10_001, false),
    ] {
        let c = cfg(Some(DrawdownPolicy {
            max_bps,
            assumed_loss_bps,
        }));
        assert_eq!(c.validate().is_ok(), ok, "{max_bps} {assumed_loss_bps}");
    }
}

/// The peak outlives a restart, and the journal alone rebuilds it.
#[test]
fn the_peak_survives_a_restart_and_replays_to_the_same_state() {
    let mut h = at_peak_1000();
    h.report_margin("900");
    set_peak(&mut h, "950", "withdrawal");
    trade(&mut h, "k1", Side::Buy, "1", "100");
    h.ref_price("X", "90");
    let back: Core = serde_json::from_str(&serde_json::to_string(&h.core).unwrap()).unwrap();
    assert_eq!(back.drawdown_view().unwrap().account_value, amt("890"));
    h.inp(Input::Boot {
        binary: "test".into(),
        kill_marker: None,
    });
    h.link_up_and_sync();
    h.margin_report(2, 1, h.now, "700");
    assert_eq!(peak(&h), Some((amt("950"), BaseSetBy::Operator)));
    assert_eq!(rule(&h), Some(RuleId::Drawdown));
    assert_eq!(h.rebuilt(), h.core);
    let back: Core = serde_json::from_str(&serde_json::to_string(&h.core).unwrap()).unwrap();
    assert_eq!(back, h.core);
    let mut again = Core::new(7);
    for rec in &h.log {
        assert_eq!(again.handle(rec.at, &rec.input).unwrap().events, rec.events);
    }
}
