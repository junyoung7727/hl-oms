//! The daily traded amount (C-MARGIN, requirement R08). Expected values are
//! literals worked out by hand, not derived from the implementation.
//!
//! The account of most tests: day base 100, limit 3 times, so 300 may be
//! traded. The price of X is 100: a quantity of 1 trades 100.

#![allow(clippy::unwrap_used)]

mod common;
use common::*;
use oms_core::num::SCALE;
use oms_core::*;

const DAY: u64 = 86_400 * SEC;

fn cfg(times: Option<i64>) -> CoreConfig {
    let mut cfg = config_with_margin();
    let margin = cfg.policy.margin.as_mut().unwrap();
    margin.max_daily_traded = times.map(|n| Ratio(n * SCALE));
    cfg
}

/// Day base 100, limit 300, one minute into a UTC day.
fn at_base_100() -> H {
    let mut h = H::configured(cfg(Some(3)));
    h.now = 20_000 * DAY + 60 * SEC;
    h.link_up_and_sync();
    h.report_margin("100");
    h.ref_price("X", "100");
    h
}

/// `qty` of X at 100 is ordered and filled at once.
fn trade(h: &mut H, key: &str, side: Side, qty: &str) -> Output {
    let id = h.accept("a", key, side, qty, "100");
    h.placed_open(id, key);
    h.fill(id, key, qty, "100")
}

fn traded(h: &H) -> Amount {
    h.core.margin.traded
}

fn rule(h: &H) -> Option<RuleId> {
    h.core.margin.reducing.as_ref().map(|r| r.rule)
}

fn op(h: &mut H, cmd: OperatorCmd) {
    let out = h.inp(Input::Operator(cmd));
    assert!(
        matches!(out.reply, Some(Reply::Operator(Ok(_)))),
        "{:?}",
        out.reply
    );
}

/// A loop that never loses and never holds more than 1: 300 is allowed, the
/// next smallest fill is not. The resting order is cancelled, plain orders
/// are refused and the position can still be sold.
#[test]
fn buying_and_selling_in_a_loop_ends_in_reducing() {
    let mut h = at_base_100();
    let bid = h.accept("b", "bid", Side::Buy, "0.2", "90");
    h.placed_open(bid, "bid");
    trade(&mut h, "k1", Side::Buy, "1");
    trade(&mut h, "k2", Side::Sell, "1");
    trade(&mut h, "k3", Side::Buy, "1");
    assert_eq!((traded(&h), rule(&h)), (amt("300"), None));

    let id = h.accept("a", "k4", Side::Sell, "0.5", "100");
    h.placed_open(id, "k4");
    let out = h.fill(id, "t4", "0.001", "100");
    let cancel = |order_id| Event::CancelRequested {
        order_id,
        by: Actor::Rule(RuleId::DailyTraded),
    };
    assert!(out.events.contains(&Event::ReducingEntered {
        rule: RuleId::DailyTraded,
        detail: "traded 300.1 since the day base was set, more than the limit 300".into(),
    }));
    assert!(out.events.contains(&cancel(bid)) && out.events.contains(&cancel(id)));

    assert_eq!(
        h.reject("a", "k5", Side::Buy, "0.1", "100"),
        vec![RejectReason::Hold(HoldReason::Reducing)]
    );
    let sell = h.reduce_only_req("a", "k6", Side::Sell, "0.4", "100");
    assert!(matches!(h.new_order(sell), NewOrderReply::Accepted { .. }));
}

/// The fill that passes the limit completes its order. That order is closed,
/// not cancelled.
#[test]
fn the_order_completed_by_the_last_fill_gets_no_cancel() {
    let mut h = at_base_100();
    trade(&mut h, "k1", Side::Buy, "1");
    trade(&mut h, "k2", Side::Sell, "2");
    let out = trade(&mut h, "k3", Side::Buy, "0.5");
    assert_eq!(rule(&h), Some(RuleId::DailyTraded));
    assert!(!out.events.iter().any(|e| e.name() == "cancel_requested"));
}

/// A partial fill counts for what it filled, a repeated one not again.
#[test]
fn partial_fills_count_once_each() {
    let mut h = at_base_100();
    let id = h.accept("a", "k1", Side::Buy, "1", "100");
    h.placed_open(id, "v1");
    for (key, total) in [("t1", "30"), ("t1", "30"), ("t2", "60")] {
        h.fill(id, key, "0.3", "100");
        assert_eq!(traded(&h), amt(total), "{key}");
    }
}

/// Only our orders are judged: a trade by hand at the venue is a mismatch
/// of its own and does not use up the amount.
#[test]
fn a_fill_that_is_not_ours_does_not_count() {
    let mut h = at_base_100();
    h.venue(VenueInput::Fill(FillIn {
        key: fkey("x1"),
        order_id: None,
        venue_oid: Some(void("by-hand")),
        instrument: iid("X"),
        side: Side::Buy,
        qty: q("9"),
        px: px("100"),
        fee: amt("0"),
        venue_ts: h.now,
        is_maker: None,
        recv_ns: None,
    }));
    assert_eq!(h.core.stats.external_fills, 1);
    assert_eq!((traded(&h), rule(&h)), (amt("0"), None));
}

/// The count belongs to the day base. A fill after midnight and before the
/// first report of the new day still counts for the old one, so no fill
/// falls between two days.
#[test]
fn the_count_starts_again_with_the_day_base_of_the_next_day() {
    let mut h = at_base_100();
    trade(&mut h, "k1", Side::Buy, "2");
    h.now = 20_001 * DAY + SEC;
    h.ref_price("X", "100");
    h.margin_report(h.session, 90, 20_001 * DAY - SEC, "100");
    assert_eq!(traded(&h), amt("200"));
    trade(&mut h, "k2", Side::Sell, "0.5");
    assert_eq!(traded(&h), amt("250"));
    h.margin_report(h.session, 91, h.now, "100");
    assert_eq!(traded(&h), amt("0"));
    assert_eq!(rule(&h), None);
}

/// A new day does not release the latch; a person does, and the amount
/// starts again from there.
#[test]
fn only_the_operator_ends_it_and_the_count_starts_again() {
    let mut h = at_base_100();
    trade(&mut h, "k1", Side::Buy, "2");
    trade(&mut h, "k2", Side::Sell, "2");
    assert_eq!(rule(&h), Some(RuleId::DailyTraded));
    h.now = 20_001 * DAY + SEC;
    h.report_margin("100");
    assert_eq!(rule(&h), Some(RuleId::DailyTraded));
    let note = || "the loop is fixed".to_string();
    op(&mut h, OperatorCmd::ClearReduce { note: note() });
    assert_eq!((traded(&h), rule(&h)), (amt("0"), None));
    h.ref_price("X", "100");
    trade(&mut h, "k3", Side::Buy, "1");
    assert_eq!((traded(&h), rule(&h)), (amt("100"), None));
}

/// An account with nothing, or less, in it is not latched by a count of zero.
#[test]
fn an_account_value_of_zero_or_below_does_not_latch_without_a_trade() {
    for value in ["0", "-5"] {
        let mut cfg = cfg(Some(3));
        cfg.policy.margin.as_mut().unwrap().daily_loss_bps = u32::MAX;
        let mut h = H::ready_with(cfg);
        h.report_margin(value);
        h.ref_price("X", "100");
        assert_eq!(rule(&h), None, "{value}");
    }
}

/// Without the rule nothing is counted or written.
#[test]
fn without_the_rule_nothing_is_counted_and_no_bytes_are_added() {
    let mut h = H::ready_with(cfg(None));
    h.report_margin("100");
    h.ref_price("X", "100");
    for i in 0..5 {
        let side = if i % 2 == 0 { Side::Buy } else { Side::Sell };
        trade(&mut h, &format!("k{i}"), side, "1");
    }
    assert_eq!((traded(&h), rule(&h)), (amt("0"), None));
    let text = serde_json::to_string(&(&h.log, &h.core)).unwrap();
    assert!(!text.contains("\"traded\"") && !text.contains("daily_traded"));
}

#[test]
fn the_limit_must_be_positive() {
    for (times, ok) in [(1, true), (0, false), (-1, false)] {
        assert_eq!(cfg(Some(times)).validate().is_ok(), ok, "{times}");
    }
}

#[test]
fn status_shows_what_was_traded_and_the_limit() {
    let mut h = at_base_100();
    trade(&mut h, "k1", Side::Buy, "1");
    let view = serde_json::to_value(h.core.margin_view(h.now).unwrap()).unwrap();
    assert_eq!(
        view["daily_traded"],
        serde_json::json!({"traded": "100", "limit": "300"})
    );
}

/// A restart does not give the amount back, and the journal rebuilds it.
#[test]
fn the_count_survives_a_restart_and_replays_to_the_same_state() {
    let mut h = at_base_100();
    trade(&mut h, "k1", Side::Buy, "2");
    h.inp(Input::Boot {
        binary: "test".into(),
        kill_marker: None,
    });
    assert_eq!(traded(&h), amt("200"));
    h.link_up_and_sync();
    h.report_margin("100");
    h.ref_price("X", "100");
    trade(&mut h, "k2", Side::Sell, "1.5");
    assert_eq!(rule(&h), Some(RuleId::DailyTraded));
    assert_eq!(h.rebuilt(), h.core);
    let back: Core = serde_json::from_str(&serde_json::to_string(&h.core).unwrap()).unwrap();
    assert_eq!(back, h.core);
    let mut again = Core::new(7);
    for rec in &h.log {
        assert_eq!(again.handle(rec.at, &rec.input).unwrap().events, rec.events);
    }
}

fn activate(h: &mut H, version: u32, times: Option<i64>) {
    let mut new = cfg(times);
    new.version = version;
    let out = h.inp(Input::Config(Box::new(new)));
    assert!(
        matches!(out.reply, Some(Reply::Config(Ok(_)))),
        "{:?}",
        out.reply
    );
}

/// 250 traded, 1.5 of X held.
fn buy_2_sell_half(h: &mut H) {
    trade(h, "k1", Side::Buy, "2");
    trade(h, "k1s", Side::Sell, "0.5");
    assert_eq!(traded(h), amt("250"));
}

/// Nothing is counted while the rule is off, so it comes back at zero.
#[test]
fn switching_the_rule_off_and_on_starts_at_zero() {
    let mut h = at_base_100();
    buy_2_sell_half(&mut h);
    let v = h.core.config.version;
    activate(&mut h, v + 1, None);
    assert_eq!(traded(&h), amt("0"));
    let text = serde_json::to_string(&h.core).unwrap();
    assert!(!text.contains("\"traded\""));
    trade(&mut h, "k2", Side::Sell, "1");
    activate(&mut h, v + 2, Some(3));
    assert_eq!(traded(&h), amt("0"));
    trade(&mut h, "k3", Side::Sell, "1");
    assert_eq!((traded(&h), rule(&h)), (amt("100"), None));
    assert_eq!(h.rebuilt(), h.core);
}

/// Yesterday's 250 is past the lowered limit of 200, but the new day has not
/// traded anything: the link and the first report do not trip the rule.
#[test]
fn a_lowered_limit_does_not_judge_yesterdays_total() {
    let mut h = at_base_100();
    buy_2_sell_half(&mut h);
    h.now += DAY;
    let v = h.core.config.version;
    activate(&mut h, v + 1, Some(2));
    h.link_up_and_sync();
    assert_eq!((traded(&h), rule(&h)), (amt("250"), None));
    h.report_margin("100");
    assert_eq!((traded(&h), rule(&h)), (amt("0"), None));
}

/// On the same day the next fill, however small, is judged by the new limit.
#[test]
fn a_lowered_limit_is_judged_at_the_next_fill() {
    let mut h = at_base_100();
    buy_2_sell_half(&mut h);
    let v = h.core.config.version;
    activate(&mut h, v + 1, Some(2));
    h.report_margin("100");
    assert_eq!(rule(&h), None);
    trade(&mut h, "k2", Side::Sell, "0.1");
    assert_eq!(rule(&h), Some(RuleId::DailyTraded));
}
