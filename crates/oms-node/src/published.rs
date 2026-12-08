//! The published read model.
//!
//! This is a copy of the domain state built only from records that are
//! already durable, plus bookkeeping the dashboard and the local API read.
//! Only the commit stage writes it. Readers take a read lock, copy what they
//! need and release; they never touch the authoritative core, and nothing
//! read here is fed back into an order decision.
//!
//! The copy can lag the authoritative state by the records that are still on
//! their way to disk. It never runs ahead of the journal.

use crate::util::{Hist, HistSummary};
use oms_api::{AccountMsg, EventMsg, ServerMsg};
use oms_core::*;
use serde::Serialize;
use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex, RwLock, RwLockReadGuard};
use tokio::sync::mpsc;

/// Most trace entries kept per order.
const TRACE_PER_ORDER: usize = 200;
/// Most recent records kept for the activity view.
const RECENT: usize = 2000;
/// Most recent inputs kept that changed nothing (duplicates and the like).
const NOOPS: usize = 500;

/// One journal record with what the execution layer observed around it.
#[derive(Clone, Debug, Serialize)]
pub struct TraceEntry {
    pub record: Record,
    /// Wall-clock time at which the record was known durable.
    pub durable_at: Ts,
    /// Commands released to the gateway because of this record.
    pub commands: Vec<VenueCommand>,
    /// Reply released to the requester because of this record.
    pub reply: Option<Reply>,
    pub queue_us: u64,
    pub core_us: u64,
    pub persist_us: u64,
}

/// An input that produced no event. Not journaled; kept only as a bounded,
/// lossy diagnostic.
#[derive(Clone, Debug, Serialize)]
pub struct NoopEntry {
    pub at: Ts,
    pub input: Input,
    pub reply: Option<Reply>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct OrderTrace {
    pub entries: Vec<Arc<TraceEntry>>,
    /// True if older entries were dropped to respect the per-order cap. The
    /// journal still has them.
    pub truncated: bool,
}

#[derive(Clone, Debug, Default)]
pub struct StageHists {
    pub queue: Hist,
    pub core: Hist,
    pub persist: Hist,
    pub total: Hist,
    pub sync: Hist,
    pub batch: Hist,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct PipelineStats {
    pub inputs: u64,
    pub records: u64,
    pub noop_inputs: u64,
    pub commits: u64,
    pub journal_bytes: u64,
    pub commands_released: u64,
    pub replies_released: u64,
    pub events_published: u64,
    pub subscribers_dropped: u64,
    pub last_batch: u64,
    pub max_batch: u64,
    pub last_commit_at: Ts,
    pub last_sync_us: u64,
    pub snapshots: u64,
    pub last_snapshot_seq: u64,
    pub last_snapshot_at: Ts,
    pub last_snapshot_error: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct StageSummary {
    /// Waiting in the input queue.
    pub queue: HistSummary,
    /// Inside `Core::handle`.
    pub core: HistSummary,
    /// From the end of the decision to the record being durable.
    pub persist: HistSummary,
    /// From enqueue to durable.
    pub total: HistSummary,
    /// One journal write plus flush.
    pub sync: HistSummary,
    /// Records per commit.
    pub batch: HistSummary,
}

pub struct Inner {
    pub core: Core,
    pub durable_seq: u64,
    pub traces: BTreeMap<OrderId, OrderTrace>,
    pub recent: VecDeque<Arc<TraceEntry>>,
    pub noops: VecDeque<NoopEntry>,
    pub stats: PipelineStats,
    pub hists: StageHists,
}

/// What a subscriber asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Topic {
    /// `subscribe`: the events of the strategy's orders.
    Orders,
    /// `subscribe_account`: the account events that concern the strategy.
    Account,
}

/// Names one subscription of this process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SubId(u64);

struct Subscriber {
    id: SubId,
    /// `None` receives every strategy's events (admin socket).
    strategy: Option<StrategyId>,
    /// One channel for all of them, so their messages leave in journal order.
    topics: Vec<Topic>,
    tx: mpsc::Sender<ServerMsg>,
}

#[derive(Default)]
struct Subscribers {
    list: Vec<Subscriber>,
    last_id: u64,
}

pub struct Published {
    inner: RwLock<Inner>,
    subs: Mutex<Subscribers>,
}

impl Published {
    pub fn new(core: Core, durable_seq: u64) -> Published {
        Published {
            inner: RwLock::new(Inner {
                core,
                durable_seq,
                traces: BTreeMap::new(),
                recent: VecDeque::new(),
                noops: VecDeque::new(),
                stats: PipelineStats::default(),
                hists: StageHists::default(),
            }),
            subs: Mutex::default(),
        }
    }

    pub fn read(&self) -> RwLockReadGuard<'_, Inner> {
        self.inner.read().unwrap_or_else(|e| e.into_inner())
    }

    pub fn write(&self) -> std::sync::RwLockWriteGuard<'_, Inner> {
        self.inner.write().unwrap_or_else(|e| e.into_inner())
    }

    pub fn subscribe(&self, strategy: Option<StrategyId>, topic: Topic, buffer: usize) -> (SubId, mpsc::Receiver<ServerMsg>) {
        let (tx, rx) = mpsc::channel(buffer);
        let mut subs = self.subs.lock().unwrap_or_else(|e| e.into_inner());
        subs.last_id += 1;
        let id = SubId(subs.last_id);
        subs.list.push(Subscriber {
            id,
            strategy,
            topics: vec![topic],
            tx,
        });
        (id, rx)
    }

    /// Adds a topic to a subscription: true if it is new to it. `None` if
    /// the subscription was dropped.
    pub fn add_topic(&self, id: SubId, topic: Topic) -> Option<bool> {
        let mut subs = self.subs.lock().unwrap_or_else(|e| e.into_inner());
        let s = subs.list.iter_mut().find(|s| s.id == id)?;
        let new = !s.topics.contains(&topic);
        if new {
            s.topics.push(topic);
        }
        Some(new)
    }

    /// Sends the order events of one durable record, then its account events
    /// (ADR-050), to the subscribers they concern. A subscriber whose buffer is
    /// full is dropped: its channel closes, the connection sees that and ends,
    /// and the client resynchronises by querying. Returns (delivered, dropped).
    pub fn fan_out(&self, rec: &Record, core: &Core) -> (u64, u64) {
        let mut subs = self.subs.lock().unwrap_or_else(|e| e.into_inner());
        let subs = &mut subs.list;
        if subs.is_empty() {
            return (0, 0);
        }
        let mut by_order: BTreeMap<OrderId, Vec<Event>> = BTreeMap::new();
        for ev in &rec.events {
            if let Some(id) = ev.order_id() {
                by_order.entry(id).or_default().push(ev.clone());
            }
        }
        let (mut delivered, mut dropped) = (0, 0);
        // Whether the subscriber stays.
        let mut send = |s: &Subscriber, msg: ServerMsg| match s.tx.try_send(msg) {
            Ok(()) => {
                delivered += 1;
                true
            }
            // The connection ended; nothing was lost that anyone reads.
            Err(mpsc::error::TrySendError::Closed(_)) => false,
            Err(mpsc::error::TrySendError::Full(_)) => {
                dropped += 1;
                false
            }
        };
        for (order_id, events) in by_order {
            let owner = core.order(order_id).map(|o| o.strategy.clone());
            let msg = EventMsg {
                seq: rec.seq,
                at: rec.at,
                order_id,
                events,
            };
            subs.retain(|s| {
                let wanted = s.topics.contains(&Topic::Orders)
                    && match (&s.strategy, &owner) {
                        (None, _) => true,
                        (Some(a), Some(b)) => a == b,
                        (Some(_), None) => false,
                    };
                if !wanted {
                    return !s.tx.is_closed();
                }
                send(s, ServerMsg::Event(msg.clone()))
            });
        }
        let account: Vec<&Event> = rec.events.iter().filter(|e| e.account_instrument().is_some()).collect();
        if !account.is_empty() {
            subs.retain(|s| {
                let wanted: Vec<Event> = account
                    .iter()
                    .filter(|_| s.topics.contains(&Topic::Account))
                    .filter(|e| s.strategy.as_ref().is_none_or(|st| core.account_event_concerns(e, st)))
                    .map(|e| (*e).clone())
                    .collect();
                if wanted.is_empty() {
                    return !s.tx.is_closed();
                }
                let msg = AccountMsg {
                    seq: rec.seq,
                    at: rec.at,
                    account: wanted,
                };
                send(s, ServerMsg::Account(msg))
            });
        }
        (delivered, dropped)
    }
}

impl Inner {
    /// Applies one durable record to the copy and files its trace.
    pub fn publish(&mut self, entry: TraceEntry) -> Result<(), CoreFault> {
        self.core.replay(&entry.record)?;
        self.durable_seq = entry.record.seq;
        let entry = Arc::new(entry);
        let mut ids: Vec<OrderId> = entry.record.events.iter().filter_map(|e| e.order_id()).collect();
        ids.sort();
        ids.dedup();
        for id in ids {
            let t = self.traces.entry(id).or_default();
            if t.entries.len() >= TRACE_PER_ORDER {
                t.entries.remove(1.min(t.entries.len() - 1));
                t.truncated = true;
            }
            t.entries.push(entry.clone());
        }
        for ev in &entry.record.events {
            if let Event::Purged { order_ids, .. } = ev {
                for id in order_ids {
                    self.traces.remove(id);
                }
            }
        }
        if self.recent.len() >= RECENT {
            self.recent.pop_front();
        }
        self.recent.push_back(entry);
        Ok(())
    }

    pub fn note_noop(&mut self, n: NoopEntry) {
        if self.noops.len() >= NOOPS {
            self.noops.pop_front();
        }
        self.noops.push_back(n);
        self.stats.noop_inputs += 1;
    }

    pub fn stage_summary(&self) -> StageSummary {
        StageSummary {
            queue: self.hists.queue.summary(),
            core: self.hists.core.summary(),
            persist: self.hists.persist.summary(),
            total: self.hists.total.summary(),
            sync: self.hists.sync.summary(),
            batch: self.hists.batch.summary(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sid(s: &str) -> StrategyId {
        StrategyId::new(s).unwrap()
    }

    fn iid(s: &str) -> InstrumentId {
        InstrumentId::new(s).unwrap()
    }

    /// Strategies `a` and `b` on X, `c` on Y; each has one order, 1 to 3.
    fn rig() -> Rig {
        let mut cfg: CoreConfig = serde_json::from_value(serde_json::json!({
            "version": 1, "instruments": {}, "strategies": {}, "policy": {}
        }))
        .unwrap();
        for i in ["X", "Y"] {
            cfg.instruments.insert(
                iid(i),
                InstrumentSpec {
                    qty_step: Qty::parse("0.001").unwrap(),
                    px_tick: Px::parse("0.1").unwrap(),
                    px_max_sig_figs: None,
                    min_notional: Amount::parse("0").unwrap(),
                    max_order_qty: Qty::parse("100").unwrap(),
                    max_order_notional: Amount::parse("1000000").unwrap(),
                    price_band_bps: None,
                    account_pos_min: SQty::parse("-10").unwrap(),
                    account_pos_max: SQty::parse("10").unwrap(),
                },
            );
        }
        for (s, i) in [("a", "X"), ("b", "X"), ("c", "Y")] {
            let limit = PosLimit {
                min: SQty::parse("-10").unwrap(),
                max: SQty::parse("10").unwrap(),
            };
            cfg.strategies.insert(
                sid(s),
                StrategySpec {
                    enabled: true,
                    max_open_orders: 50,
                    limits: [(iid(i), limit)].into(),
                },
            );
        }
        let mut r = Rig {
            p: Published::new(Core::new(7), 0),
            seq: 0,
        };
        r.record(vec![Event::ConfigActivated { config: Box::new(cfg) }]);
        for (n, (s, i)) in [("a", "X"), ("b", "X"), ("c", "Y")].into_iter().enumerate() {
            r.record(vec![Event::OrderAccepted {
                order_id: OrderId(n as u64 + 1),
                request: NewOrderReq {
                    strategy: sid(s),
                    client_order_id: ClientOrderId::new("k").unwrap(),
                    instrument: iid(i),
                    side: Side::Buy,
                    qty: Qty::parse("1").unwrap(),
                    px: Px::parse("100").unwrap(),
                    tif: Tif::Gtc,
                    reduce_only: false,
                    expires_at: 1,
                    market_ref: None,
                },
                config_version: 1,
                ref_px: None,
            }]);
        }
        r
    }

    struct Rig {
        p: Published,
        seq: u64,
    }

    impl Rig {
        /// One durable record, published and fanned out as the commit stage
        /// does. Returns (delivered, dropped).
        fn record(&mut self, events: Vec<Event>) -> (u64, u64) {
            self.seq += 1;
            let record = Record {
                seq: self.seq,
                at: 1_000 + self.seq,
                input: Input::Tick,
                events,
            };
            let entry = TraceEntry {
                record: record.clone(),
                durable_at: 0,
                commands: vec![],
                reply: None,
                queue_us: 0,
                core_us: 0,
                persist_us: 0,
            };
            self.p.write().publish(entry).unwrap();
            let g = self.p.read();
            self.p.fan_out(&record, &g.core)
        }
    }

    fn funding(key: &str, instrument: &str) -> Event {
        Event::FundingBooked {
            funding: FundingIn {
                key: FillKey::new(key).unwrap(),
                instrument: iid(instrument),
                amount: Amount::parse("0.25").unwrap(),
                rate: "0.0001".into(),
                venue_ts: 1,
            },
        }
    }

    fn delivery(key: &str, instrument: &str) -> Event {
        Event::VenuePositionChanged {
            change: VenuePositionChangeIn {
                key: FillKey::new(key).unwrap(),
                kind: VenueChangeKind::Delivery,
                instrument: iid(instrument),
                qty: SQty::parse("-1").unwrap(),
                px: Px::parse("100").unwrap(),
                venue_ts: 1,
            },
        }
    }

    /// An adjustment of the ledger of a strategy, or of the unattributed one.
    fn adjusted(strategy: Option<&str>) -> Event {
        Event::PositionAdjusted {
            instrument: iid("X"),
            ledger: strategy.map_or(Ledger::Unattributed, |s| Ledger::Strategy(sid(s))),
            delta: SQty::parse("-1").unwrap(),
            note: "n".into(),
            reason: AdjustReason::Operator,
        }
    }

    fn recheck(order: u64) -> Event {
        Event::OrderRecheck { order_id: OrderId(order) }
    }

    /// Everything that waits in the channel, as `seq:names`, an account
    /// message marked with `$`.
    fn drain(rx: &mut mpsc::Receiver<ServerMsg>) -> Vec<String> {
        let names = |evs: &[Event]| evs.iter().map(Event::name).collect::<Vec<_>>().join("+");
        let mut got = Vec::new();
        while let Ok(m) = rx.try_recv() {
            got.push(match m {
                ServerMsg::Event(e) => format!("{}:{}", e.seq, names(&e.events)),
                ServerMsg::Account(a) => format!("{}:${}", a.seq, names(&a.account)),
                ServerMsg::Response(r) => panic!("{r:?}"),
            });
        }
        got
    }

    /// ADR-050. Each account subscriber gets the account events that concern
    /// its strategy and nothing else; one without a strategy (admin) gets
    /// them all; a record of which nothing concerns it sends it nothing.
    #[test]
    fn an_account_subscriber_gets_the_account_events_that_concern_it() {
        let mut r = rig();
        let sub = |s: Option<&str>| r.p.subscribe(s.map(sid), Topic::Account, 16).1;
        let (mut a, mut b, mut c, mut admin) = (sub(Some("a")), sub(Some("b")), sub(Some("c")), sub(None));
        r.record(vec![recheck(1)]); // 5: an order of a
        assert_eq!(r.record(vec![funding("f1", "X"), funding("f2", "Y")]), (4, 0)); // 6
        r.record(vec![delivery("d1", "Y")]); // 7
        r.record(vec![adjusted(Some("a"))]); // 8
        // No strategy's book changes: the admin connection alone.
        assert_eq!(r.record(vec![adjusted(None)]), (1, 0)); // 9
        assert_eq!(drain(&mut a), ["6:$funding_booked", "8:$position_adjusted"]);
        assert_eq!(drain(&mut b), ["6:$funding_booked"]);
        assert_eq!(drain(&mut c), ["6:$funding_booked", "7:$venue_position_changed"]);
        assert_eq!(
            drain(&mut admin),
            [
                "6:$funding_booked+funding_booked",
                "7:$venue_position_changed",
                "8:$position_adjusted",
                "9:$position_adjusted"
            ]
        );
    }

    /// The message carries the record's number, its time and its events as
    /// the journal has them.
    #[test]
    fn an_account_message_is_the_journal_record() {
        let mut r = rig();
        let (_, mut a) = r.p.subscribe(Some(sid("a")), Topic::Account, 16);
        r.record(vec![funding("f1", "X")]);
        assert_eq!(
            a.try_recv().unwrap(),
            ServerMsg::Account(AccountMsg {
                seq: 5,
                at: 1_005,
                account: vec![funding("f1", "X")]
            })
        );
    }

    /// A subscriber of both gets one stream in journal order; within one
    /// record the order events come first.
    #[test]
    fn order_and_account_events_of_one_subscription_come_in_journal_order() {
        let mut r = rig();
        let (id, mut a) = r.p.subscribe(Some(sid("a")), Topic::Orders, 16);
        r.record(vec![funding("f0", "X")]); // 5: not asked for yet
        assert_eq!(r.p.add_topic(id, Topic::Account), Some(true));
        assert_eq!(r.p.add_topic(id, Topic::Account), Some(false), "it has it already");
        assert_eq!(r.p.add_topic(id, Topic::Orders), Some(false));
        r.record(vec![recheck(1)]); // 6
        r.record(vec![funding("f1", "X")]); // 7
        r.record(vec![adjusted(Some("a")), recheck(1)]); // 8
        r.record(vec![delivery("d1", "X")]); // 9
        r.record(vec![recheck(2)]); // 10: an order of b
        r.record(vec![recheck(1)]); // 11
        assert_eq!(
            drain(&mut a),
            [
                "6:order_recheck",
                "7:$funding_booked",
                "8:order_recheck",
                "8:$position_adjusted",
                "9:$venue_position_changed",
                "11:order_recheck"
            ]
        );
    }

    /// A client that only ever sent `subscribe` sees no change: no account
    /// message, whatever the account does.
    #[test]
    fn an_order_subscriber_gets_no_account_event() {
        let mut r = rig();
        let (_, mut a) = r.p.subscribe(Some(sid("a")), Topic::Orders, 16);
        let (_, mut admin) = r.p.subscribe(None, Topic::Orders, 16);
        assert_eq!(r.record(vec![funding("f1", "X"), adjusted(Some("a")), delivery("d1", "X")]), (0, 0));
        r.record(vec![recheck(1)]);
        assert_eq!(drain(&mut a), ["6:order_recheck"]);
        assert_eq!(drain(&mut admin), ["6:order_recheck"]);
    }

    /// As with order events: a subscriber whose buffer is full is dropped at
    /// the first account event it cannot take, gets nothing after it, and
    /// its channel closes; the others go on.
    #[test]
    fn an_account_subscriber_that_is_too_slow_is_dropped() {
        let mut r = rig();
        let (id, mut slow) = r.p.subscribe(Some(sid("a")), Topic::Account, 1);
        let (_, mut b) = r.p.subscribe(Some(sid("b")), Topic::Account, 16);
        assert_eq!(r.record(vec![funding("f1", "X")]), (2, 0)); // 5
        assert_eq!(r.record(vec![funding("f2", "X")]), (1, 1)); // 6: full
        assert_eq!(drain(&mut slow), ["5:$funding_booked"]);
        assert_eq!(r.record(vec![funding("f3", "X")]), (1, 0)); // 7
        assert_eq!(slow.try_recv(), Err(mpsc::error::TryRecvError::Disconnected));
        assert_eq!(r.p.add_topic(id, Topic::Orders), None, "a dropped subscription takes no topic");
        assert_eq!(drain(&mut b), ["5:$funding_booked", "6:$funding_booked", "7:$funding_booked"]);
    }

    /// A subscriber that left is forgotten, not counted as dropped.
    #[test]
    fn an_account_subscriber_that_left_is_not_counted_as_dropped() {
        let mut r = rig();
        let (id, rx) = r.p.subscribe(Some(sid("a")), Topic::Account, 1);
        drop(rx);
        assert_eq!(r.record(vec![funding("f1", "X")]), (0, 0));
        assert_eq!(r.p.add_topic(id, Topic::Orders), None);
    }
}
