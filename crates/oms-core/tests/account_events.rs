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

/// Funding, all four venue position changes, an external fill and an
/// adjustment of the unattributed ledger are facts of the shared account:
/// they concern every strategy that may trade the instrument, and no other.
#[test]
fn an_account_wide_event_concerns_the_strategies_of_its_instrument() {
    let h = H::configured(config_on_two_instruments());
    let mut kinds = vec![funding as fn(&str) -> Event, external];
    kinds.push(|i| change(VenueChangeKind::Adl, i));
    kinds.push(|i| change(VenueChangeKind::Takeover, i));
    kinds.push(|i| change(VenueChangeKind::Delivery, i));
    kinds.push(|i| change(VenueChangeKind::Settle, i));
    kinds.push(|i| adjusted(Ledger::Unattributed, i));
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
