//! Account events (ADR-050): the events that move the shared account's cash
//! or position without being about an order of a strategy, and which
//! strategies they concern.

#![allow(clippy::unwrap_used)]

mod common;
use common::*;
use oms_core::*;

/// The strategies of `config_on_two_instruments` that `ev` concerns.
fn concerned(core: &Core, ev: &Event) -> Vec<&'static str> {
    ["a", "b", "c"]
        .into_iter()
        .filter(|s| core.account_event_concerns(ev, &sid(s)))
        .collect()
}

/// `a` may trade X, `b` may trade Y, `c` may trade both.
fn config_on_two_instruments() -> CoreConfig {
    let mut cfg = config();
    let spec = cfg.instruments[&iid("X")].clone();
    cfg.instruments.insert(iid("Y"), spec);
    let only_x = cfg.strategies[&sid("a")].clone();
    let limit = only_x.limits[&iid("X")].clone();
    let mut only_y = only_x.clone();
    only_y.limits = [(iid("Y"), limit.clone())].into();
    let mut both = only_x;
    both.limits.insert(iid("Y"), limit);
    cfg.strategies.insert(sid("b"), only_y);
    cfg.strategies.insert(sid("c"), both);
    cfg
}

fn funding(instrument: &str) -> Event {
    Event::FundingBooked {
        funding: FundingIn {
            key: fkey("f1"),
            instrument: iid(instrument),
            amount: amt("0.25"),
            rate: "0.0001".into(),
            venue_ts: SEC,
        },
    }
}

fn change(kind: VenueChangeKind, instrument: &str) -> Event {
    Event::VenuePositionChanged {
        change: VenuePositionChangeIn {
            key: fkey("c1"),
            kind,
            instrument: iid(instrument),
            qty: sq("-1"),
            px: px("100"),
            venue_ts: SEC,
        },
    }
}

fn external(instrument: &str) -> Event {
    Event::ExternalFillBooked {
        fill: FillIn {
            key: fkey("e1"),
            order_id: None,
            venue_oid: None,
            instrument: iid(instrument),
            side: Side::Sell,
            qty: q("1"),
            px: px("100"),
            fee: amt("0"),
            venue_ts: SEC,
            is_maker: None,
            recv_ns: None,
        },
    }
}

fn adjusted(ledger: Ledger, instrument: &str) -> Event {
    Event::PositionAdjusted {
        instrument: iid(instrument),
        ledger,
        delta: sq("-1"),
        note: "n".into(),
        reason: AdjustReason::Operator,
    }
}

/// Funding, all four venue position changes and an external fill are facts
/// of the shared account: they concern every strategy that may trade the
/// instrument, and no other.
#[test]
fn an_account_wide_event_concerns_the_strategies_of_its_instrument() {
    let h = H::configured(config_on_two_instruments());
    let mut kinds = vec![funding as fn(&str) -> Event, external];
    kinds.push(|i| change(VenueChangeKind::Adl, i));
    kinds.push(|i| change(VenueChangeKind::Takeover, i));
    kinds.push(|i| change(VenueChangeKind::Delivery, i));
    kinds.push(|i| change(VenueChangeKind::Settle, i));
    for make in kinds {
        for (i, want) in [("X", vec!["a", "c"]), ("Y", vec!["b", "c"]), ("Z", vec![])] {
            let ev = make(i);
            assert_eq!(ev.account_instrument(), Some(&iid(i)), "{ev:?}");
            assert_eq!(concerned(&h.core, &ev), want, "{ev:?}");
        }
    }
}

/// An adjustment of one strategy's ledger concerns that strategy alone:
/// not the others that trade the instrument, and that strategy also on an
/// instrument it may not trade.
#[test]
fn an_adjustment_of_a_strategy_ledger_concerns_only_that_strategy() {
    let h = H::configured(config_on_two_instruments());
    for i in ["X", "Y"] {
        let ev = adjusted(Ledger::Strategy(sid("a")), i);
        assert_eq!(ev.account_instrument(), Some(&iid(i)));
        assert_eq!(concerned(&h.core, &ev), ["a"], "{ev:?}");
    }
}

/// An adjustment of the unattributed ledger changes no strategy's book, so it
/// concerns none: not one that may trade the instrument, nor one that holds a
/// position on it.
#[test]
fn an_adjustment_of_the_unattributed_ledger_concerns_no_strategy() {
    let mut h = H::ready_with(config_on_two_instruments());
    h.long("a", "k1", "2");
    for i in ["X", "Y"] {
        let ev = adjusted(Ledger::Unattributed, i);
        assert_eq!(ev.account_instrument(), Some(&iid(i)));
        assert!(concerned(&h.core, &ev).is_empty(), "{ev:?}");
    }
}

/// A strategy that adds the adjustments it is sent to its position has what
/// the OMS has in its book. After a delivery the operator moves the change
/// from the unattributed ledger to the strategy's, which takes one adjustment
/// of each; after another change the next position answer settles the rest
/// on the unattributed ledger by itself.
#[test]
fn the_adjustments_a_strategy_is_sent_add_up_to_its_book() {
    let mut h = H::ready();
    h.long("a", "k1", "2");
    let mut own = h.book("a").pos;
    let from = h.log.len();
    let delivered = |h: &mut H, key: &str, qty: &str| {
        h.advance(SEC);
        let venue_ts = h.log.last().unwrap().at;
        h.venue(VenueInput::PositionChange(VenuePositionChangeIn {
            key: fkey(key),
            kind: VenueChangeKind::Delivery,
            instrument: iid("X"),
            qty: sq(qty),
            px: px("100"),
            venue_ts,
        }));
    };
    delivered(&mut h, "d1", "-2");
    for (ledger, delta) in [
        (Ledger::Strategy(sid("a")), "-2"),
        (Ledger::Unattributed, "2"),
    ] {
        h.op(OperatorCmd::AdjustPosition {
            instrument: iid("X"),
            ledger,
            delta: sq(delta),
            note: "n".into(),
        })
        .unwrap();
    }
    delivered(&mut h, "d2", "-1");
    h.advance(SEC);
    let (session, queried_at) = (h.core.link.session, h.now);
    h.advance(1);
    h.venue(VenueInput::Positions {
        session,
        queried_at,
        positions: vec![],
    });
    let mut reasons = Vec::new();
    for ev in h.log[from..].iter().flat_map(|r| &r.events) {
        if let Event::PositionAdjusted { delta, reason, .. } = ev {
            reasons.push(*reason);
            if h.core.account_event_concerns(ev, &sid("a")) {
                own = own.checked_add(*delta).unwrap();
            }
        }
    }
    use AdjustReason::*;
    assert_eq!(reasons, [Operator, Operator, SnapshotAfterVenueChange]);
    assert_eq!((h.book("a").pos, own), (sq("0"), sq("0")));
}

/// A strategy that holds a book on an instrument still hears of it after
/// the instrument left its limits: a delisted position is settled then.
#[test]
fn a_strategy_with_a_book_on_the_instrument_is_concerned_without_a_limit() {
    let mut h = H::ready();
    h.long("a", "k1", "2");
    let mut cfg = config();
    cfg.version = 2;
    for s in ["a", "b"] {
        cfg.strategies.get_mut(&sid(s)).unwrap().limits.clear();
    }
    h.inp(Input::Config(Box::new(cfg)));
    assert_eq!(h.core.config.version, 2);
    let ev = change(VenueChangeKind::Delivery, "X");
    assert_eq!(concerned(&h.core, &ev), ["a"]);
}

/// An event of an order, and one that moves no cash and no position, is not
/// an account event.
#[test]
fn other_events_are_not_account_events() {
    let mut h = H::ready();
    let id = h.accept("a", "k1", Side::Buy, "1", "100");
    h.placed_open(id, "v1");
    h.fill(id, "t1", "0.4", "100");
    h.ref_price("X", "100");
    let mut events: Vec<Event> = h.log.iter().flat_map(|r| r.events.clone()).collect();
    events.push(Event::VenueChangeSettled {
        instrument: iid("X"),
    });
    for name in [
        "fill_booked",
        "order_accepted",
        "ref_price_updated",
        "booted",
    ] {
        assert!(events.iter().any(|e| e.name() == name), "{name}");
    }
    for ev in &events {
        assert_eq!(ev.account_instrument(), None, "{ev:?}");
        assert!(concerned(&h.core, ev).is_empty(), "{ev:?}");
    }
}
