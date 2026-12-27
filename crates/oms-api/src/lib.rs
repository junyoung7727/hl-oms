//! Wire protocol between strategies or operators and the OMS process.
//!
//! Transport: a Unix domain socket on the same host. Framing: one JSON object
//! per line (`\n` terminated), at most [`MAX_LINE`] bytes. A connection sends
//! [`Request`]s and receives [`ServerMsg`]s. Each request carries an `id` that
//! the matching response repeats; responses to different requests on one
//! connection may arrive in any order. Unsolicited [`ServerMsg::Event`]s
//! arrive after `subscribe`, [`ServerMsg::Account`]s after
//! `subscribe_account`.
//!
//! Two sockets exist, and a third with the monitoring gate. The trading
//! socket accepts the strategy operations. The admin socket additionally
//! accepts operator operations. The monitor socket accepts only `hello`,
//! `ping` and the watcher's `heartbeat`. Which process may open which socket
//! is decided by file permissions and the peer's user id.
//!
//! Amounts, prices and quantities are decimal strings; times are microseconds
//! since the Unix epoch on the host clock.

#![cfg_attr(test, allow(clippy::unwrap_used))]

pub mod client;
pub mod ctl;

use oms_core::*;
use serde::{Deserialize, Serialize};

/// Longest accepted line, request or response, newline excluded.
pub const MAX_LINE: usize = 64 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    pub id: u64,
    #[serde(flatten)]
    pub op: Op,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Op {
    /// Must be the first request. A strategy connection states its strategy;
    /// an operator connection states none.
    Hello {
        strategy: Option<StrategyId>,
        #[serde(default)]
        client: String,
    },
    Ping,
    NewOrder {
        client_order_id: ClientOrderId,
        instrument: InstrumentId,
        side: Side,
        qty: Qty,
        px: Px,
        tif: Tif,
        #[serde(default)]
        reduce_only: bool,
        /// Absolute, so that a repeated request is byte-for-byte the same
        /// request. The send is not placed after this time.
        expires_at: Ts,
        /// The order book state the strategy decided on (U13c). Journaled
        /// with the order; not part of the idempotency comparison.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        market_ref: Option<MarketRef>,
    },
    Cancel {
        #[serde(default)]
        order_id: Option<OrderId>,
        #[serde(default)]
        client_order_id: Option<ClientOrderId>,
    },
    GetOrder {
        #[serde(default)]
        order_id: Option<OrderId>,
        #[serde(default)]
        client_order_id: Option<ClientOrderId>,
    },
    /// Open orders of this strategy (all strategies on the admin socket).
    ListOpen,
    Status,
    /// Start receiving order events for this strategy.
    Subscribe,
    /// Start receiving the account events that concern this strategy
    /// ([`AccountMsg`], ADR-050; every account event on an admin connection
    /// without a strategy). Independent of `subscribe`; with both, the
    /// messages of the two arrive in journal order.
    SubscribeAccount,

    // ---- admin socket only ------------------------------------------------
    Halt {
        strategy: Option<StrategyId>,
        note: String,
    },
    Resume {
        strategy: Option<StrategyId>,
        note: String,
    },
    AckMismatch {
        mismatch_id: u32,
        note: String,
    },
    ResolveOrder {
        order_id: OrderId,
        note: String,
    },
    CancelAll {
        strategy: Option<StrategyId>,
        note: String,
    },
    AdjustPosition {
        instrument: InstrumentId,
        /// `None` books to the unattributed ledger.
        strategy: Option<StrategyId>,
        delta: SQty,
        note: String,
    },
    /// End REDUCING; the current account value becomes the day base
    /// (C-MARGIN).
    ClearReduce {
        note: String,
    },
    /// Take the current account value as the day base, after a deposit or a
    /// withdrawal (C-MARGIN).
    RebaseDay {
        note: String,
    },
    /// Set the peak of the drawdown limit, after a deposit or a withdrawal
    /// or to accept a drawdown (C-MARGIN).
    SetPeak {
        value: Amount,
        note: String,
    },
    /// Write a snapshot now.
    Snapshot,
    /// Release one hold of C-HOLD: `kill`, `watcher_mismatch` or
    /// `venue_change`. Releasing the kill also removes the kill marker.
    ClearHold {
        reason: HoldKind,
        note: String,
    },

    // ---- admin socket, sent by the watcher (C-HOLD) -----------------------
    /// A check of the watcher confirmed a mismatch: plain orders are held
    /// until the operator clears it.
    WatcherMismatch {
        check: WatcherCheck,
        detail: String,
    },
    /// The watcher killed: every order is held. Answered after the latch is
    /// durable.
    WatcherKill {
        detail: String,
    },

    // ---- monitor socket, sent by the watcher (C-LIVE part 2) --------------
    /// The watcher is alive: its label and, per check `W1`..`W9`, the time
    /// of its last success in milliseconds since the epoch on the host
    /// clock, or `null` for none yet. `W1` and `W2` must be present.
    /// Answered `recorded` after the record is durable.
    Heartbeat {
        watcher: String,
        checks: std::collections::BTreeMap<String, Option<u64>>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ServerMsg {
    Response(Response),
    Event(EventMsg),
    Account(AccountMsg),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Response {
    pub id: u64,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<ApiError>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiError {
    pub code: ErrorCode,
    pub message: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    /// The line was not a valid request.
    BadRequest,
    /// `hello` has not been sent, or names something not permitted.
    Unauthorized,
    /// The operation is not available on this socket.
    Forbidden,
    /// The input queue is full or the rate limit is exhausted. Nothing was
    /// recorded; the request may be repeated with the same key.
    Overloaded,
    /// The OMS is stopping.
    Unavailable,
    NotFound,
    Internal,
}

/// A durable journal record, as delivered to a subscriber.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventMsg {
    /// Journal sequence of the record. Increases; gaps are records about
    /// other strategies.
    pub seq: u64,
    pub at: Ts,
    pub order_id: OrderId,
    pub events: Vec<Event>,
}

/// The account events of one durable journal record that concern the
/// subscriber (ADR-050): `funding_booked`, `venue_position_changed` (ADL,
/// takeover, delivery, settlement), `external_fill_booked` and
/// `position_adjusted`.
///
/// A strategy is sent a `position_adjusted` only of its own ledger, and only
/// that changes its book. The other three carry the whole account's amount or
/// quantity, not the strategy's share; they must not be added to its
/// position. An admin connection without a strategy is sent the adjustments
/// of every ledger.
///
/// Nothing is replayed. After a reconnect: `hello`, `subscribe_account`,
/// then `status`; its books hold every record up to `journal.durable_seq`,
/// so a message with `seq` at or below that is dropped.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountMsg {
    /// Journal sequence of the record. The order events of the same record
    /// carry the same number.
    pub seq: u64,
    pub at: Ts,
    pub account: Vec<Event>,
}

impl Response {
    pub fn ok(id: u64, result: impl Serialize) -> Response {
        Response {
            id,
            ok: true,
            result: serde_json::to_value(result).ok(),
            error: None,
        }
    }
    pub fn err(id: u64, code: ErrorCode, message: impl Into<String>) -> Response {
        Response {
            id,
            ok: false,
            result: None,
            error: Some(ApiError {
                code,
                message: message.into(),
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The documented request shape parses, and a response keeps its shape.
    #[test]
    fn wire_examples() {
        let line = r#"{"id":7,"op":"new_order","client_order_id":"k1","instrument":"BTC","side":"buy","qty":"0.001","px":"70000","tif":"gtc","expires_at":1700000005000000}"#;
        let r: Request = serde_json::from_str(line).unwrap();
        assert_eq!(r.id, 7);
        match r.op {
            Op::NewOrder { qty, px, reduce_only, .. } => {
                assert_eq!(qty, Qty::parse("0.001").unwrap());
                assert_eq!(px, Px::parse("70000").unwrap());
                assert!(!reduce_only);
            }
            other => panic!("{other:?}"),
        }
        // Numbers are refused where decimal strings are required.
        let bad = line.replace(r#""qty":"0.001""#, r#""qty":0.001"#);
        assert!(serde_json::from_str::<Request>(&bad).is_err());

        let resp = Response::ok(7, NewOrderReply::Accepted { order_id: OrderId(3) });
        let json = serde_json::to_string(&ServerMsg::Response(resp.clone())).unwrap();
        assert_eq!(json, r#"{"id":7,"ok":true,"result":{"accepted":{"order_id":3}}}"#);
        assert_eq!(serde_json::from_str::<ServerMsg>(&json).unwrap(), ServerMsg::Response(resp));
    }

    /// U18b1. The operator's `clear_hold` and the watcher's two inputs, as
    /// the watcher (U19) writes them without this crate; a check outside
    /// W1..W4 or an unknown hold does not parse.
    #[test]
    fn wire_examples_of_the_holds() {
        let r: Request = serde_json::from_str(r#"{"id":1,"op":"watcher_mismatch","check":"W2","detail":"positions differ"}"#).unwrap();
        assert_eq!(
            r.op,
            Op::WatcherMismatch {
                check: WatcherCheck::W2,
                detail: "positions differ".into()
            }
        );
        let r: Request = serde_json::from_str(r#"{"id":2,"op":"watcher_kill","detail":"W5: the OMS is silent"}"#).unwrap();
        assert_eq!(r.op, Op::WatcherKill { detail: "W5: the OMS is silent".into() });
        let r: Request = serde_json::from_str(r#"{"id":3,"op":"clear_hold","reason":"venue_change","note":"ADL seen"}"#).unwrap();
        assert_eq!(
            r.op,
            Op::ClearHold {
                reason: HoldKind::VenueChange,
                note: "ADL seen".into()
            }
        );
        for bad in [
            r#"{"id":4,"op":"watcher_mismatch","check":"W5","detail":"d"}"#,
            r#"{"id":4,"op":"watcher_mismatch","check":"w1","detail":"d"}"#,
            r#"{"id":4,"op":"watcher_mismatch","detail":"d"}"#,
            r#"{"id":4,"op":"clear_hold","reason":"operator_account","note":"n"}"#,
            r#"{"id":4,"op":"watcher_kill"}"#,
        ] {
            assert!(serde_json::from_str::<Request>(bad).is_err(), "{bad}");
        }
    }

    /// U18b4. The watcher's heartbeat as C-LIVE part 2 writes it (the
    /// watcher builds it without this crate): milliseconds or `null` per
    /// check; a line without `checks` or with a time that is not a number
    /// does not parse.
    #[test]
    fn wire_example_of_the_heartbeat() {
        let line = r#"{"id": 7, "op": "heartbeat", "watcher": "watcher-1", "checks": {"W1": 1763700000123, "W2": 1763700000456, "W3": 1763699999000, "W4": null}}"#;
        let r: Request = serde_json::from_str(line).unwrap();
        assert_eq!(r.id, 7);
        let Op::Heartbeat { watcher, checks } = r.op else {
            panic!("{:?}", r.op)
        };
        assert_eq!(watcher, "watcher-1");
        let got: Vec<(&str, Option<u64>)> = checks.iter().map(|(k, v)| (k.as_str(), *v)).collect();
        assert_eq!(
            got,
            [("W1", Some(1763700000123)), ("W2", Some(1763700000456)), ("W3", Some(1763699999000)), ("W4", None)]
        );
        for bad in [
            r#"{"id":8,"op":"heartbeat","watcher":"w"}"#,
            r#"{"id":8,"op":"heartbeat","checks":{"W1":1,"W2":1}}"#,
            r#"{"id":8,"op":"heartbeat","watcher":"w","checks":{"W1":"1","W2":1}}"#,
            r#"{"id":8,"op":"heartbeat","watcher":"w","checks":{"W1":-1,"W2":1}}"#,
        ] {
            assert!(serde_json::from_str::<Request>(bad).is_err(), "{bad}");
        }
    }

    /// ADR-050. The account subscription's request and message; an order
    /// event line and a response still read as before, and each of the three
    /// server lines reads as its own kind.
    #[test]
    fn wire_examples_of_the_account_subscription() {
        let r: Request = serde_json::from_str(r#"{"id":4,"op":"subscribe_account"}"#).unwrap();
        assert_eq!((r.id, r.op), (4, Op::SubscribeAccount));

        let line = r#"{"seq":12,"at":1700000000000000,"account":[{"funding_booked":{"funding":{"key":"BTCUSDT:f1","instrument":"BTCUSDT","amount":"0.25","rate":"0.0001","venue_ts":1700000000000000}}}]}"#;
        let ServerMsg::Account(m) = serde_json::from_str(line).unwrap() else {
            panic!("not read as an account message")
        };
        assert_eq!((m.seq, m.at, m.account.len()), (12, 1_700_000_000_000_000, 1));
        assert_eq!(m.account[0].name(), "funding_booked");
        assert_eq!(serde_json::to_string(&ServerMsg::Account(m)).unwrap(), line);

        let order = r#"{"seq":13,"at":1,"order_id":3,"events":[{"order_recheck":{"order_id":3}}]}"#;
        assert!(matches!(serde_json::from_str(order).unwrap(), ServerMsg::Event(EventMsg { seq: 13, .. })));
        let resp = r#"{"id":7,"ok":true,"result":"subscribed"}"#;
        assert!(matches!(serde_json::from_str(resp).unwrap(), ServerMsg::Response(Response { id: 7, .. })));
    }

    /// U13c. A new order may carry the order book state it was decided on;
    /// a line without it parses as before, and a bad name is refused.
    #[test]
    fn a_new_order_line_may_carry_a_market_ref() {
        let line = r#"{"id":8,"op":"new_order","client_order_id":"k1","instrument":"BTC","side":"buy","qty":"0.001","px":"70000","tif":"gtc","expires_at":1700000005000000,"market_ref":{"venue":"bybit","market":"linear","symbol":"BTCUSDT","channel":"orderbook.50","update_id":42,"venue_ts_ns":1,"recv_ns":2}}"#;
        let r: Request = serde_json::from_str(line).unwrap();
        let Op::NewOrder { market_ref: Some(m), .. } = r.op else {
            panic!("{:?}", r.op)
        };
        assert_eq!((m.channel.as_str(), m.update_id), ("orderbook.50", Some(42)));
        let bad = line.replace(r#""symbol":"BTCUSDT""#, r#""symbol":"BTC USDT""#);
        assert!(serde_json::from_str::<Request>(&bad).is_err());
    }
}
