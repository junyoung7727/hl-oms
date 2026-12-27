//! Decisions: how each input turns into events.
//!
//! `Core::handle` is a pure function of (state, record time, input). It reads
//! no clock, file, socket or random source. Every mutation goes through
//! `Tx::emit`, which applies the event with the same `Core::apply` that
//! recovery uses and derives the gateway command, if the event calls for one.
//!
//! A `CoreFault` leaves the in-memory state partially updated. The caller
//! must stop without journaling the record; the journal then still describes
//! the state before this input.

use crate::core::{Core, CoreFault};
use crate::event::*;
use crate::ids::*;
use crate::input::*;
use crate::model::*;
use crate::num::*;

/// What a kill trigger did (C-HOLD, C-KILL).
enum KillTrigger {
    Latched,
    /// Latched, and the loop of this process has not confirmed yet: the
    /// running loop covers the new trigger.
    AlreadyLatched,
    /// Latched and confirmed at the venue: the confirmation is void and a
    /// new loop runs.
    Rearmed,
}

struct Tx<'a> {
    core: &'a mut Core,
    at: Ts,
    out: Output,
}

impl Core {
    /// Processes one input at record time `at`. `at` must not decrease
    /// between calls; the sequencer guarantees that.
    pub fn handle(&mut self, at: Ts, input: &Input) -> Result<Output, CoreFault> {
        let mut tx = Tx {
            core: self,
            at,
            out: Output::default(),
        };
        match input {
            Input::Boot { binary, kill_marker } => tx.boot(binary, kill_marker.as_deref())?,
            Input::Config(cfg) => tx.config(cfg)?,
            Input::NewOrder(r) => tx.new_order(r)?,
            Input::Cancel(c) => tx.cancel(c)?,
            Input::Operator(cmd) => tx.operator(cmd)?,
            Input::Venue(v) => {
                tx.venue(v)?;
                // Only a fill can pass the limit. A total that a new config
                // finds past it waits for the next fill: that total may be
                // yesterday's until the first margin report of the day.
                if tx.out.events.iter().any(|e| matches!(e, Event::FillBooked { .. })) {
                    tx.judge_daily_traded()?;
                }
            }
            Input::Watcher(w) => tx.watcher(w)?,
            Input::Session(s) => tx.session(s)?,
            Input::Tick => tx.tick()?,
            Input::Storage { low, free_bytes } => {
                if *low != tx.core.storage_low {
                    tx.emit(Event::StorageLowChanged {
                        low: *low,
                        free_bytes: *free_bytes,
                    })?;
                }
            }
        }
        Ok(tx.out)
    }
}

impl Tx<'_> {
    fn emit(&mut self, ev: Event) -> Result<(), CoreFault> {
        self.core.apply(self.at, &ev)?;
        if let Some(cmd) = self.core.command_for(&ev) {
            self.out.commands.push(cmd);
        }
        self.out.events.push(ev);
        Ok(())
    }

    /// Raises a mismatch unless an unacknowledged one with the same kind and
    /// subject already exists.
    fn raise(&mut self, kind: MismatchKind, subject: String, detail: String) -> Result<(), CoreFault> {
        let exists = self
            .core
            .mismatches
            .values()
            .any(|m| m.acked.is_none() && m.kind == kind && m.subject == subject);
        if exists {
            return Ok(());
        }
        let id = self.core.next_mismatch_id;
        self.emit(Event::MismatchRaised {
            id,
            kind,
            subject,
            detail,
        })
    }

    fn open_ids(&self) -> Vec<OrderId> {
        self.core.open.iter().copied().collect()
    }

    // ---- lifecycle --------------------------------------------------------

    fn boot(&mut self, binary: &str, kill_marker: Option<&str>) -> Result<(), CoreFault> {
        let boot = self.core.boot + 1;
        // A new data directory does not inherit the account's history: fills
        // older than its first start (less a clock margin) are not its
        // business. Positions that already exist are adopted explicitly.
        let fill_floor = if boot == 1 {
            self.at.saturating_sub(self.core.config.policy.absence_margin_us)
        } else {
            self.core.fill_floor
        };
        self.emit(Event::Booted {
            boot,
            binary: binary.to_string(),
            fill_floor,
        })?;
        // The kill marker latches in the boot record itself (C-HOLD): no
        // order can be decided before it.
        if let Some(text) = kill_marker {
            self.latch_kill(HoldSource::Marker, text.to_string())?;
        }
        for id in self.open_ids() {
            let Some(o) = self.core.orders.get(&id) else { continue };
            let pending_without_result = o.phase == Phase::PendingSend && o.doubt.is_none();
            let cancel_inflight = o.cancel.as_ref().filter(|c| c.inflight).map(|c| c.attempts);
            if pending_without_result {
                self.emit(Event::OrderInDoubt {
                    order_id: id,
                    reason: DoubtReason::Restart,
                    detail: "the process restarted before a send result was recorded".into(),
                })?;
            }
            if let Some(attempt) = cancel_inflight {
                self.emit(Event::CancelOutcomeNoted {
                    order_id: id,
                    attempt,
                    outcome: CancelOutcome::LostOnRestart,
                })?;
            }
        }
        Ok(())
    }

    fn config(&mut self, cfg: &crate::config::CoreConfig) -> Result<(), CoreFault> {
        if *cfg == self.core.config {
            self.out.reply = Some(Reply::Config(Ok(cfg.version)));
            return Ok(());
        }
        let mut errs = cfg.validate().err().unwrap_or_default();
        if cfg.version <= self.core.config.version {
            errs.push(format!(
                "version {} must exceed the active version {}",
                cfg.version, self.core.config.version
            ));
        }
        // Exposure that already exists must stay describable under the new
        // configuration; otherwise books would refer to unknown instruments.
        for (i, b) in &self.core.account {
            if !b.is_empty() && (b.pos.0 != 0 || b.open_orders > 0) && !cfg.instruments.contains_key(i) {
                errs.push(format!("instrument {i} has exposure and cannot be removed"));
            }
        }
        for id in &self.core.open {
            if let Some(o) = self.core.orders.get(id) {
                if !cfg.strategies.contains_key(&o.strategy) {
                    errs.push(format!("strategy {} has open orders and cannot be removed", o.strategy));
                }
            }
        }
        if !errs.is_empty() {
            errs.sort();
            errs.dedup();
            self.out.reply = Some(Reply::Config(Err(errs)));
            return Ok(());
        }
        self.emit(Event::ConfigActivated {
            config: Box::new(cfg.clone()),
        })?;
        self.out.reply = Some(Reply::Config(Ok(cfg.version)));
        Ok(())
    }

    // ---- new order --------------------------------------------------------

    fn new_order(&mut self, r: &NewOrderReq) -> Result<(), CoreFault> {
        if let Some(id) = self.core.lookup_client(&r.strategy, &r.client_order_id) {
            let Some(o) = self.core.orders.get(&id) else {
                return crate::core::fault("idempotency index points to a missing order");
            };
            let same = o.instrument == r.instrument
                && o.side == r.side
                && o.qty == r.qty
                && o.px == r.px
                && o.tif == r.tif
                && o.reduce_only == r.reduce_only
                && o.expires_at == r.expires_at;
            self.out.reply = Some(Reply::NewOrder(if same {
                NewOrderReply::Duplicate {
                    order_id: id,
                    phase: o.phase,
                    cum_qty: o.cum_qty,
                }
            } else {
                NewOrderReply::Conflict { order_id: id }
            }));
            return Ok(());
        }

        let reasons = self.check_new_order(r);
        if !reasons.is_empty() {
            self.emit(Event::RequestRejected {
                request: r.clone(),
                reasons: reasons.clone(),
            })?;
            self.out.reply = Some(Reply::NewOrder(NewOrderReply::Rejected { reasons }));
            return Ok(());
        }

        let order_id = OrderId(self.core.next_order_id);
        let ref_px = self.core.ref_px.get(&r.instrument).map(|p| p.px);
        self.emit(Event::OrderAccepted {
            order_id,
            request: r.clone(),
            config_version: self.core.config.version,
            ref_px,
        })?;
        self.out.reply = Some(Reply::NewOrder(NewOrderReply::Accepted { order_id }));
        Ok(())
    }

    /// Every reason the request must be refused. Empty means acceptable. The
    /// whole check reads one consistent state and the reservation is made by
    /// the event emitted right after it, inside the same input.
    fn check_new_order(&self, r: &NewOrderReq) -> Vec<RejectReason> {
        use RejectReason as R;
        let core = &*self.core;
        let cfg = &core.config;
        let mut why = Vec::new();

        // Hold table (ADR-008 §7 as amended by ADR-018): with a margin
        // policy, a reduce-only order passes the holds that refuse only
        // plain orders. Without one every hold refuses every new order.
        let margin_rules_on = cfg.policy.margin.is_some();
        for h in core.holds(Some(&r.strategy)) {
            // A venue-setting hold is about one instrument only.
            if matches!(&h, HoldReason::VenueSetting(i) if *i != r.instrument) {
                continue;
            }
            if margin_rules_on && r.reduce_only && h.refuses_only_plain_orders() {
                continue;
            }
            why.push(R::Hold(h));
        }
        // Margin rules are on: a plain order needs a fresh margin report. A
        // reduce-only order does not, so a position can be reduced while the
        // venue's queries fail.
        let needs_fresh_report = margin_rules_on && !r.reduce_only;
        if needs_fresh_report && !core.margin_report_is_fresh(self.at) {
            why.push(R::MarginUnavailable);
        }
        let Some(strategy) = cfg.strategies.get(&r.strategy) else {
            why.push(R::UnknownStrategy);
            return why;
        };
        if !strategy.enabled {
            why.push(R::StrategyDisabled);
        }
        let Some(inst) = cfg.instruments.get(&r.instrument) else {
            why.push(R::UnknownInstrument);
            return why;
        };
        let strategy_limit = strategy.limits.get(&r.instrument);
        if strategy_limit.is_none() {
            why.push(R::InstrumentNotAllowed);
        }

        if self.at >= r.expires_at {
            why.push(R::Expired);
        } else if r.expires_at - self.at > cfg.policy.max_expiry_horizon_us {
            why.push(R::ExpiryTooFar);
        }

        if r.qty.0 <= 0 {
            why.push(R::QtyNotPositive);
        } else {
            if r.qty.0 % inst.qty_step.0 != 0 {
                why.push(R::QtyStep);
            }
            if r.qty > inst.max_order_qty {
                why.push(R::MaxOrderQty);
            }
        }
        if r.px.0 <= 0 {
            why.push(R::PxNotPositive);
        } else {
            if r.px.0 % inst.px_tick.0 != 0 {
                why.push(R::PxTick);
            }
            if let Some(max) = inst.px_max_sig_figs {
                let is_integer = r.px.0 % SCALE == 0;
                if !is_integer && significant_digits(r.px.0) > max {
                    why.push(R::PxSigFigs);
                }
            }
        }
        if r.qty.0 > 0 && r.px.0 > 0 {
            // Each bound is checked with the rounding that cannot let a
            // value through: down against the minimum, up against the maximum.
            match (notional_floor(r.px, r.qty), notional_ceil(r.px, r.qty)) {
                (Some(low), Some(high)) => {
                    if low < inst.min_notional {
                        why.push(R::BelowMinNotional);
                    }
                    if high > inst.max_order_notional {
                        why.push(R::MaxOrderNotional);
                    }
                }
                _ => why.push(R::Overflow),
            }
            if let Some(bps) = inst.price_band_bps {
                let fresh = core
                    .ref_px
                    .get(&r.instrument)
                    .filter(|p| self.at.saturating_sub(p.at) <= cfg.policy.ref_price_max_age_us);
                match fresh {
                    None => why.push(R::RefPriceUnavailable),
                    Some(p) => {
                        // Only the aggressive side is bounded: a buy far above
                        // or a sell far below the reference price.
                        let px = i128::from(r.px.0);
                        let rf = i128::from(p.px.0);
                        let band = i128::from(bps);
                        let outside = match r.side {
                            Side::Buy => px * ONE_IN_BPS > rf * (ONE_IN_BPS + band),
                            Side::Sell => px * ONE_IN_BPS < rf * (ONE_IN_BPS - band),
                        };
                        if outside {
                            why.push(R::PriceBand);
                        }
                    }
                }
            }
        }

        let policy = &cfg.policy;
        if core.open.len() as u64 >= u64::from(policy.max_open_orders) {
            why.push(R::MaxOpenOrdersAccount);
        }
        if core.strategy_open_orders(&r.strategy) >= strategy.max_open_orders {
            why.push(R::MaxOpenOrdersStrategy);
        }
        if core.inflight_sends >= policy.max_inflight_sends {
            why.push(R::GatewayBusy);
        }
        if core.orders.len() as u64 >= u64::from(policy.max_orders_in_memory) {
            why.push(R::CapacityExhausted);
        }

        // Position bounds including every fill that could still happen.
        if r.qty.0 > 0 {
            let acct = core.account_book(&r.instrument);
            match reach_after(&acct, r.side, r.qty) {
                None => why.push(R::Overflow),
                Some(v) => {
                    let ok = match r.side {
                        Side::Buy => v <= inst.account_pos_max.0,
                        Side::Sell => v >= inst.account_pos_min.0,
                    };
                    if !ok {
                        why.push(R::AccountPositionLimit);
                    }
                }
            }
            if let Some(lim) = strategy_limit {
                let book = core.strategy_book(&r.strategy, &r.instrument);
                match reach_after(&book, r.side, r.qty) {
                    None => why.push(R::Overflow),
                    Some(v) => {
                        let ok = match r.side {
                            Side::Buy => v <= lim.max.0,
                            Side::Sell => v >= lim.min.0,
                        };
                        if !ok {
                            why.push(R::StrategyPositionLimit);
                        }
                    }
                }
            }
        }
        // Leverage gate (C-MARGIN). A reduce-only order is not judged; it
        // still counts in the exposure of the orders that follow.
        if let Some(margin) = &cfg.policy.margin {
            if !r.reduce_only && r.qty.0 > 0 && r.px.0 > 0 {
                why.extend(core.leverage_gate(margin, r, self.at));
            }
        }
        why.dedup();
        why
    }

    // ---- cancel -----------------------------------------------------------

    fn cancel(&mut self, c: &CancelReq) -> Result<(), CoreFault> {
        let found = match &c.target {
            CancelTarget::Order(id) => self.core.orders.get(id).map(|o| o.id),
            CancelTarget::Client {
                strategy,
                client_order_id,
            } => self.core.lookup_client(strategy, client_order_id),
        };
        let Some(id) = found else {
            self.out.reply = Some(Reply::Cancel(CancelReply::NotFound));
            return Ok(());
        };
        let Some(o) = self.core.orders.get(&id) else {
            self.out.reply = Some(Reply::Cancel(CancelReply::NotFound));
            return Ok(());
        };
        if let Actor::Strategy(s) = &c.actor {
            if *s != o.strategy {
                self.out.reply = Some(Reply::Cancel(CancelReply::NotOwner));
                return Ok(());
            }
        }
        if o.is_closed() {
            self.out.reply = Some(Reply::Cancel(CancelReply::AlreadyClosed { order_id: id }));
            return Ok(());
        }
        if o.cancel.is_some() && !self.cancel_exhausted(id) {
            self.out.reply = Some(Reply::Cancel(CancelReply::AlreadyRequested { order_id: id }));
            return Ok(());
        }
        // Either the first request, or a repeated one after every attempt of
        // the earlier request ended without confirmation: asking again must
        // be able to try again.
        self.emit(Event::CancelRequested {
            order_id: id,
            by: c.actor.clone(),
        })?;
        self.maybe_send_cancel(id)?;
        self.out.reply = Some(Reply::Cancel(CancelReply::Requested { order_id: id }));
        Ok(())
    }

    /// True if a cancel was requested, nothing is in flight or confirmed, and
    /// the attempts of the current budget are used up.
    fn cancel_exhausted(&self, id: OrderId) -> bool {
        let max = self.core.config.policy.cancel_max_attempts;
        self.core
            .orders
            .get(&id)
            .and_then(|o| o.cancel.as_ref())
            .is_some_and(|c| !c.inflight && !c.confirmed && c.used() >= max)
    }

    /// Releases a cancel attempt if one is due. A cancel request never frees
    /// the order's reservation; only terminal evidence does.
    fn maybe_send_cancel(&mut self, id: OrderId) -> Result<(), CoreFault> {
        let policy = &self.core.config.policy;
        let Some(o) = self.core.orders.get(&id) else { return Ok(()) };
        let Some(c) = &o.cancel else { return Ok(()) };
        let sendable_phase = match o.phase {
            Phase::Working => true,
            // An order whose send outcome is unknown may exist; cancelling by
            // client id is harmless if it does not.
            Phase::PendingSend => o.doubt.is_some(),
            Phase::Closing | Phase::Closed => false,
        };
        let backoff_over = c.used() == 0 || self.at.saturating_sub(c.last_attempt_at) >= policy.cancel_retry_backoff_us;
        if self.core.link.up
            && sendable_phase
            && !c.inflight
            && !c.confirmed
            && c.used() < policy.cancel_max_attempts
            && backoff_over
        {
            let attempt = c.attempts + 1;
            self.emit(Event::CancelSent { order_id: id, attempt })?;
        }
        Ok(())
    }

    // ---- operator ---------------------------------------------------------

    fn operator(&mut self, cmd: &OperatorCmd) -> Result<(), CoreFault> {
        let reply: Result<String, String> = match cmd {
            OperatorCmd::Halt { scope, note } => {
                if let Scope::Strategy(s) = scope {
                    if !self.core.config.strategies.contains_key(s) {
                        self.out.reply = Some(Reply::Operator(Err(format!("unknown strategy {s}"))));
                        return Ok(());
                    }
                }
                self.emit(Event::OperatorHalted {
                    scope: scope.clone(),
                    note: note.clone(),
                })?;
                Ok("halted".into())
            }
            OperatorCmd::Resume { scope, note } => {
                let halted = match scope {
                    Scope::Account => self.core.halt_account.is_some(),
                    Scope::Strategy(s) => self.core.halt_strategy.contains_key(s),
                };
                if halted {
                    self.emit(Event::OperatorResumed {
                        scope: scope.clone(),
                        note: note.clone(),
                    })?;
                    Ok("resumed".into())
                } else {
                    Err("scope is not halted by an operator".into())
                }
            }
            OperatorCmd::AckMismatch { id, note } => match self.core.mismatches.get(id) {
                Some(m) if m.acked.is_none() => {
                    self.emit(Event::MismatchAcked {
                        id: *id,
                        note: note.clone(),
                    })?;
                    Ok("acknowledged".into())
                }
                Some(_) => Err("mismatch already acknowledged".into()),
                None => Err("unknown mismatch".into()),
            },
            OperatorCmd::ResolveOrder { order_id, note } => match self.core.orders.get(order_id) {
                Some(o) if !o.is_closed() => {
                    self.emit(Event::OrderClosed {
                        order_id: *order_id,
                        reason: CloseReason::Manual { note: note.clone() },
                    })?;
                    Ok("closed".into())
                }
                Some(_) => Err("order already closed".into()),
                None => Err("unknown order".into()),
            },
            OperatorCmd::CancelAll { scope, .. } => {
                let mut n = 0u32;
                for id in self.open_ids() {
                    let Some(o) = self.core.orders.get(&id) else { continue };
                    let in_scope = match scope {
                        Scope::Account => true,
                        Scope::Strategy(s) => *s == o.strategy,
                    };
                    if in_scope && (o.cancel.is_none() || self.cancel_exhausted(id)) {
                        self.emit(Event::CancelRequested {
                            order_id: id,
                            by: Actor::Operator,
                        })?;
                        self.maybe_send_cancel(id)?;
                        n += 1;
                    }
                }
                Ok(format!("cancel requested for {n} orders"))
            }
            OperatorCmd::AdjustPosition {
                instrument,
                ledger,
                delta,
                note,
            } => {
                let known_ledger = match ledger {
                    Ledger::Unattributed => true,
                    Ledger::Strategy(s) => self.core.config.strategies.contains_key(s),
                };
                let acct = self.core.account_book(instrument);
                let target = match ledger {
                    Ledger::Unattributed => self.core.unattributed.get(instrument).cloned().unwrap_or_default(),
                    Ledger::Strategy(s) => self.core.strategy_book(s, instrument),
                };
                if !self.core.config.instruments.contains_key(instrument) {
                    Err(format!("unknown instrument {instrument}"))
                } else if !known_ledger {
                    Err("unknown strategy".into())
                } else if acct.pos.checked_add(*delta).is_none() || target.pos.checked_add(*delta).is_none() {
                    Err("adjustment overflows the position".into())
                } else {
                    self.emit(Event::PositionAdjusted {
                        instrument: instrument.clone(),
                        ledger: ledger.clone(),
                        delta: *delta,
                        note: note.clone(),
                        reason: AdjustReason::Operator,
                    })?;
                    Ok("adjusted".into())
                }
            }
            OperatorCmd::ClearReduce { note } => match self.clear_reduce_refusal(note) {
                Some(refusal) => Err(refusal.text().into()),
                None => {
                    self.clear_reduce(note)?;
                    Ok("cleared".into())
                }
            },
            OperatorCmd::RebaseDay { note } => match self.rebase_day_refusal(note) {
                Some(refusal) => Err(refusal.text().into()),
                None => {
                    self.rebase_on_the_report()?;
                    Ok("rebased".into())
                }
            },
            OperatorCmd::SetPeak { value, note } => match self.set_peak_refusal(*value, note) {
                Some(refusal) => Err(refusal.text().into()),
                None => {
                    self.emit(Event::PeakSet {
                        value: *value,
                        set_by: BaseSetBy::Operator,
                    })?;
                    Ok("peak set".into())
                }
            },
            OperatorCmd::ClearHold { reason, note } => match self.clear_hold_refusal(*reason, note) {
                Some(refusal) => Err(refusal.text()),
                None => {
                    self.emit(Event::HoldCleared {
                        hold: *reason,
                        note: note.clone(),
                    })?;
                    Ok("cleared".into())
                }
            },
        };
        self.out.reply = Some(Reply::Operator(reply));
        Ok(())
    }

    /// Why `clear-reduce` cannot be taken now, if it cannot (C-MARGIN, 해제).
    /// The release is decided on numbers the venue gave within the last
    /// `margin_max_age_us`, and every release carries a reason.
    fn clear_reduce_refusal(&self, note: &str) -> Option<MarginRefusal> {
        let nothing_to_clear = self.core.margin.reducing.is_none();
        if nothing_to_clear {
            return Some(MarginRefusal::NotReducing);
        }
        let clear_on_a_fresh_report = self.core.margin_report_is_fresh(self.at);
        if !clear_on_a_fresh_report {
            return Some(MarginRefusal::MarginUnavailable);
        }
        // A position near liquidation is not released into more risk. There
        // is no way around this: no force option.
        let mm_condition_holds = match (&self.core.config.policy.margin, &self.core.margin.report) {
            (Some(policy), Some(report)) => position_under_the_mm_line(report, policy.mm_buffer_bps).is_some(),
            _ => false,
        };
        if mm_condition_holds {
            return Some(MarginRefusal::MmBufferActive);
        }
        // The same for the account of a cross-margin venue (judgment, U17d).
        let account_mm_holds = match (&self.core.config.policy.margin, &self.core.margin.report) {
            (Some(policy), Some(report)) => match (policy.account_mm_rate_max_bps, &report.account_mm) {
                (Some(max_bps), Some(a)) => account_mm_at_or_above(a, max_bps),
                _ => false,
            },
            _ => false,
        };
        if account_mm_holds {
            return Some(MarginRefusal::AccountMmActive);
        }
        // Unlike the day base, the peak is not moved by the release: a used
        // up drawdown is accepted by a command of its own, `set-peak`.
        let floor_is_reached = self.core.margin.report.as_ref().is_some_and(|r| self.core.floor_reached(r).is_some());
        if floor_is_reached {
            return Some(MarginRefusal::DrawdownActive);
        }
        let clear_has_a_note = !note.trim().is_empty();
        if !clear_has_a_note {
            return Some(MarginRefusal::NoteRequired);
        }
        None
    }

    /// Why `clear-hold` cannot be taken now, if it cannot (C-HOLD). There is
    /// no force option: a kill is released only after the kill loop of
    /// this process answered, and only while the core's own book has no
    /// open order, whatever the loop answered (a gateway without cancel-all
    /// answers `unsupported` and cancels nothing).
    fn clear_hold_refusal(&self, reason: HoldKind, note: &str) -> Option<HoldRefusal> {
        let core = &*self.core;
        let held = match reason {
            HoldKind::Kill => core.kill.is_some(),
            HoldKind::WatcherMismatch => core.watcher_mismatch.is_some(),
            HoldKind::VenueChange => core.venue_change.is_some(),
        };
        if !held {
            return Some(HoldRefusal::NotHeld);
        }
        let clear_has_a_note = !note.trim().is_empty();
        if !clear_has_a_note {
            return Some(HoldRefusal::NoteRequired);
        }
        let kill_unconfirmed = core.kill.as_ref().is_some_and(|k| k.confirmed_at.is_none());
        if reason == HoldKind::Kill && kill_unconfirmed {
            return Some(HoldRefusal::KillUnconfirmed);
        }
        let kill_orders_open = core.open.len();
        if reason == HoldKind::Kill && kill_orders_open > 0 {
            return Some(HoldRefusal::KillOrdersOpen(kill_orders_open));
        }
        if reason == HoldKind::VenueChange && !core.venue_change_wait.is_empty() {
            return Some(HoldRefusal::VenueChangePending);
        }
        None
    }

    /// Latches the kill switch unless it is latched (C-HOLD): a later
    /// trigger while the loop has not confirmed emits nothing and the first
    /// note stays. A trigger after the confirmation of this process voids
    /// it (`kill_rearmed`, C-KILL): a new loop must confirm zero again,
    /// since orders may have reached the venue after the last check. An
    /// `unsupported` answer confirmed nothing at the venue and stays: the
    /// gateway would answer the same, and `kill_orders_open` holds the clear.
    fn latch_kill(&mut self, source: HoldSource, note: String) -> Result<KillTrigger, CoreFault> {
        let Some(k) = &self.core.kill else {
            self.emit(Event::HoldSet {
                hold: HoldKind::Kill,
                source,
                note,
            })?;
            return Ok(KillTrigger::Latched);
        };
        if k.confirmed_at.is_none() || k.outcome != Some(KillOutcome::Confirmed) {
            return Ok(KillTrigger::AlreadyLatched);
        }
        self.emit(Event::KillRearmed { source, note })?;
        Ok(KillTrigger::Rearmed)
    }

    // ---- watcher (C-HOLD) -------------------------------------------------

    fn watcher(&mut self, w: &WatcherInput) -> Result<(), CoreFault> {
        let reply = match w {
            // The node refuses an empty or overlong detail before the core
            // sees it.
            WatcherInput::Mismatch { detail, .. } | WatcherInput::Kill { detail } if detail.trim().is_empty() => {
                Err("bad_request: the detail is empty".to_string())
            }
            WatcherInput::Mismatch { detail, .. } | WatcherInput::Kill { detail } if detail.len() > WATCHER_DETAIL_MAX => {
                Err(format!("bad_request: the detail is longer than {WATCHER_DETAIL_MAX} bytes"))
            }
            WatcherInput::Mismatch { check, detail } => {
                if self.core.watcher_mismatch.is_some() {
                    Ok("already held".to_string())
                } else {
                    self.emit(Event::HoldSet {
                        hold: HoldKind::WatcherMismatch,
                        source: check.source(),
                        note: detail.clone(),
                    })?;
                    Ok("held".to_string())
                }
            }
            WatcherInput::Kill { detail } => Ok(match self.latch_kill(HoldSource::Watcher, detail.clone())? {
                KillTrigger::Latched => "latched".to_string(),
                KillTrigger::AlreadyLatched => "already latched".to_string(),
                KillTrigger::Rearmed => KILL_REARMED_REPLY.to_string(),
            }),
            WatcherInput::Heartbeat { watcher, checks } => self.heartbeat(watcher, checks)?,
        };
        self.out.reply = Some(Reply::Operator(reply));
        Ok(())
    }

    // ---- the monitoring gate (C-LIVE part 2) ------------------------------

    /// A heartbeat of the watcher: refused without a gate, with a wrong
    /// shape or with a check time from the future (nothing recorded); else
    /// recorded, and the verdict at this record time.
    fn heartbeat(
        &mut self,
        watcher: &str,
        checks: &std::collections::BTreeMap<String, Option<Ts>>,
    ) -> Result<Result<String, String>, CoreFault> {
        if self.core.config.policy.monitor.is_none() {
            return Ok(Err("bad_request: no monitoring gate is configured; nothing was recorded".to_string()));
        }
        if let Some(why) = heartbeat_shape_refusal(watcher, checks) {
            return Ok(Err(format!("bad_request: {why}; nothing was recorded")));
        }
        // A watcher stamping ahead of the node's clock must not make a check
        // look fresh. (A backward step of the host clock holds the record
        // time instead; the gate's timers then stand still, C-LIVE part 2.)
        let latest = self.at.saturating_add(HEARTBEAT_AHEAD_MAX_US);
        if let Some((check, t)) = checks.iter().find_map(|(c, t)| t.filter(|t| *t > latest).map(|t| (c, t))) {
            return Ok(Err(format!(
                "bad_request: {check} succeeded at {t}, more than {HEARTBEAT_AHEAD_MAX_US} µs after the record time {}; nothing was recorded",
                self.at
            )));
        }
        self.emit(Event::WatcherHeartbeat {
            watcher: watcher.to_string(),
            checks: checks.clone(),
        })?;
        self.monitor_verdict()?;
        Ok(Ok("recorded".to_string()))
    }

    /// Records the gate's verdict at this record time when it differs from
    /// the state. A different reason while still unmonitored records
    /// nothing: the time since stays.
    fn monitor_verdict(&mut self) -> Result<(), CoreFault> {
        let Some((monitored, reason)) = self.core.monitor_verdict(self.at) else {
            return Ok(());
        };
        if self.core.monitor.as_ref().is_some_and(|m| m.monitored != monitored) {
            self.emit(Event::MonitorChanged { monitored, reason })?;
        }
        Ok(())
    }

    /// The gate on a tick: the verdict, then stage 2. Unmonitored for longer
    /// than `unmonitored_cancel_us` while the link is up, every resting plain
    /// order without a cancel request gets one, as the margin stale cancel.
    fn monitor_tick(&mut self) -> Result<(), CoreFault> {
        self.monitor_verdict()?;
        if self.core.link.up && self.core.monitor_cancel_due(self.at) {
            self.rule_cancel_plain_orders(RuleId::Unmonitored, ExhaustedCancel::Leave, None)?;
        }
        Ok(())
    }

    // ---- strategy liveness (C-LIVE) ---------------------------------------

    fn session(&mut self, s: &SessionInput) -> Result<(), CoreFault> {
        let reply = match s {
            SessionInput::Lost { strategy, .. } if !self.core.config.strategies.contains_key(strategy) => {
                Err(format!("bad_request: unknown strategy {strategy}"))
            }
            // Held once: the first reason and time stay.
            SessionInput::Lost { strategy, .. } if self.core.strategy_link.contains_key(strategy) => {
                Ok("already held".to_string())
            }
            SessionInput::Lost { strategy, why } => {
                self.emit(Event::StrategyLinkLost {
                    strategy: strategy.clone(),
                    why: why.clone(),
                })?;
                // That strategy's resting plain orders, in the same record.
                // Its reduce-only orders and every other strategy's orders
                // stay.
                self.rule_cancel_plain_orders(RuleId::StrategyLink, ExhaustedCancel::Leave, Some(strategy))?;
                Ok("held".to_string())
            }
            SessionInput::Hello { strategy } if self.core.strategy_link.contains_key(strategy) => {
                self.emit(Event::StrategyLinkRestored {
                    strategy: strategy.clone(),
                })?;
                Ok("restored".to_string())
            }
            SessionInput::Hello { .. } => Ok("not held".to_string()),
        };
        self.out.reply = Some(Reply::Operator(reply));
        Ok(())
    }

    /// Why `rebase-day` cannot be taken now, if it cannot (C-MARGIN, 기준
    /// 재설정). It does not look at REDUCING.
    fn rebase_day_refusal(&self, note: &str) -> Option<MarginRefusal> {
        let rebase_on_a_fresh_report = self.core.margin_report_is_fresh(self.at);
        if !rebase_on_a_fresh_report {
            return Some(MarginRefusal::MarginUnavailable);
        }
        let rebase_has_a_note = !note.trim().is_empty();
        if !rebase_has_a_note {
            return Some(MarginRefusal::NoteRequired);
        }
        None
    }

    /// Why `set-peak` cannot be taken now, if it cannot (C-MARGIN). A value
    /// below the account value would be raised again by the next report.
    fn set_peak_refusal(&self, value: Amount, note: &str) -> Option<MarginRefusal> {
        let rule_is_on = self.core.config.policy.margin.as_ref().is_some_and(|m| m.drawdown.is_some());
        if !rule_is_on {
            return Some(MarginRefusal::DrawdownOff);
        }
        let set_on_a_fresh_report = self.core.margin_report_is_fresh(self.at);
        if !set_on_a_fresh_report {
            return Some(MarginRefusal::MarginUnavailable);
        }
        let account_value = self.core.margin.report.as_ref().map_or(Amount(0), |r| r.account_value);
        if value <= Amount(0) || value < account_value {
            return Some(MarginRefusal::PeakTooLow);
        }
        let set_has_a_note = !note.trim().is_empty();
        if !set_has_a_note {
            return Some(MarginRefusal::NoteRequired);
        }
        None
    }

    /// Ends REDUCING on the newest report: its account value becomes the day
    /// base first, so that the loss that tripped the rule does not trip it
    /// again on the next report, and a further loss is measured from here.
    fn clear_reduce(&mut self, note: &str) -> Result<(), CoreFault> {
        let old_base = self.core.margin.day_base.as_ref().map(|base| base.value);
        let Some(new_base) = self.rebase_on_the_report()? else {
            return Ok(());
        };
        self.emit(Event::ReducingCleared {
            note: note.to_string(),
            old_base,
            new_base,
        })
    }

    /// Sets the day base to the account value and the UTC day of the newest
    /// report, by the operator. The day is the report's, also when it is
    /// earlier than the base's. Returns the new base value.
    fn rebase_on_the_report(&mut self) -> Result<Option<Amount>, CoreFault> {
        let Some(report) = &self.core.margin.report else {
            return Ok(None);
        };
        let (day, value) = (report.queried_at / DAY_US, report.account_value);
        self.emit(Event::DayBaseSet {
            day,
            value,
            set_by: BaseSetBy::Operator,
        })?;
        Ok(Some(value))
    }

    // ---- venue ------------------------------------------------------------

    fn venue(&mut self, v: &VenueInput) -> Result<(), CoreFault> {
        match v {
            VenueInput::Link { up, session, reason } => self.on_link(*up, *session, reason),
            VenueInput::SendResult { order_id, outcome, .. } => self.on_send_result(*order_id, outcome),
            VenueInput::CancelResult {
                order_id,
                attempt,
                outcome,
                ..
            } => self.on_cancel_result(*order_id, *attempt, outcome),
            VenueInput::OrderStatus(s) => self.on_status(s),
            VenueInput::StatusNotFound {
                order_id, queried_at, ..
            } => self.on_not_found(*order_id, *queried_at),
            VenueInput::Fill(f) => self.on_fill(f),
            VenueInput::Funding(f) => self.on_funding(f),
            VenueInput::PositionChange(c) => self.on_venue_change(c),
            VenueInput::UnclassifiedExecution {
                key,
                instrument,
                exec_type,
                detail,
                venue_ts,
            } => self.on_unclassified(key, instrument, exec_type, detail, *venue_ts),
            VenueInput::FillsSynced { session, up_to } => self.on_fills_synced(*session, *up_to),
            VenueInput::OpenOrders {
                session,
                queried_at,
                orders,
            } => self.on_open_orders(*session, *queried_at, orders),
            VenueInput::Positions {
                session,
                queried_at,
                positions,
            } => self.on_positions(*session, *queried_at, positions),
            VenueInput::RefPrice {
                instrument,
                px,
                venue_ts,
            } => {
                if px.0 > 0 && self.core.config.instruments.contains_key(instrument) {
                    self.emit(Event::RefPriceUpdated {
                        instrument: instrument.clone(),
                        px: *px,
                        venue_ts: *venue_ts,
                    })?;
                }
                Ok(())
            }
            VenueInput::MarginReport(r) => self.on_margin_report(r),
            VenueInput::MarginReportInvalid {
                session,
                seq,
                queried_at,
                reason,
            } => {
                if !self.takes_margin_input(*session) {
                    return Ok(());
                }
                self.emit(Event::MarginReportRejected {
                    session: *session,
                    seq: *seq,
                    queried_at: *queried_at,
                    reason: reason.clone(),
                })
            }
            VenueInput::VenueSetting {
                session,
                instrument,
                isolated,
                leverage,
            } => {
                if !self.takes_margin_input(*session) || !self.core.config.instruments.contains_key(instrument) {
                    return Ok(());
                }
                self.emit(Event::VenueSettingNoted {
                    session: *session,
                    instrument: instrument.clone(),
                    isolated: *isolated,
                    leverage: *leverage,
                })
            }
            VenueInput::AccountMode { session, mode } => {
                if !self.takes_margin_input(*session) {
                    return Ok(());
                }
                self.emit(Event::AccountModeNoted {
                    session: *session,
                    mode: mode.clone(),
                })
            }
            VenueInput::StreamLost { since, detail } => {
                let down_ms = self.at.saturating_sub(*since) / 1000;
                let note = format!("private stream down for {down_ms} ms (no proof of life since {since}): {detail}");
                self.latch_kill(HoldSource::Stream, note)?;
                Ok(())
            }
            VenueInput::KillLoopEnded {
                outcome,
                rounds,
                cancel_all_calls,
                detail,
            } => {
                // Only the first answer of this process to a latch counts.
                let unconfirmed = self.core.kill.as_ref().is_some_and(|k| k.confirmed_at.is_none());
                if !unconfirmed {
                    return Ok(());
                }
                self.emit(Event::KillLoopEnded {
                    outcome: *outcome,
                    rounds: *rounds,
                    cancel_all_calls: *cancel_all_calls,
                    detail: detail.clone(),
                })
            }
        }
    }

    // ---- margin reports (C-MARGIN) ----------------------------------------

    /// Whether a margin input of link session `session` is looked at at all.
    /// Without a margin policy none is. An answer to a query of another link
    /// session, or one that arrives while the link is down, is dropped: not
    /// stored and not judged.
    fn takes_margin_input(&self, session: u64) -> bool {
        if self.core.config.policy.margin.is_none() {
            return false;
        }
        self.core.link.up && session == self.core.link.session
    }

    fn on_margin_report(&mut self, r: &MarginReport) -> Result<(), CoreFault> {
        if !self.takes_margin_input(r.session) {
            return Ok(());
        }
        // Answers can overtake each other. The query number decides which is
        // newer, not the query time: the wall clock can step backwards.
        let last_seq = self.core.margin.report.as_ref().filter(|last| last.session == r.session).map(|last| last.seq);
        if last_seq.is_some_and(|last| r.seq <= last) {
            return Ok(());
        }
        // A report is one fact. One value that no rule can use refuses the
        // whole report; the last recorded report stays and keeps ageing.
        if let Some(p) = r.positions.iter().find(|p| p.max_leverage == 0) {
            return self.emit(Event::MarginReportRejected {
                session: r.session,
                seq: r.seq,
                queried_at: r.queried_at,
                reason: format!("position {}: max_leverage is zero", p.instrument),
            });
        }
        if let Some(reason) = self.account_mm_unusable(r) {
            return self.emit(Event::MarginReportRejected {
                session: r.session,
                seq: r.seq,
                queried_at: r.queried_at,
                reason,
            });
        }
        self.emit(Event::MarginReported { report: r.clone() })?;
        self.judge_mm_buffer(r)?;
        self.judge_account_mm(r)?;
        self.judge_daily_loss(r)?;
        self.roll_day_base(r)?;
        self.judge_drawdown(r)
    }

    /// Drawdown (C-MARGIN): the account value of a recorded report is at or
    /// below the floor. A value above the peak becomes the peak instead.
    fn judge_drawdown(&mut self, r: &MarginReport) -> Result<(), CoreFault> {
        let Some(policy) = self.core.config.policy.margin.as_ref().and_then(|m| m.drawdown) else {
            return Ok(());
        };
        // An account not funded yet has no peak: a floor of zero would latch
        // REDUCING on it before the first deposit.
        let peak = self.core.margin.peak.as_ref().map(|p| p.value);
        if r.account_value > peak.unwrap_or(Amount(0)) {
            return self.emit(Event::PeakSet {
                value: r.account_value,
                set_by: BaseSetBy::Report,
            });
        }
        let (Some(peak), Some(floor)) = (peak, self.core.floor_reached(r)) else {
            return Ok(());
        };
        let detail = format!(
            "account value {} is at or below the floor {}, {} bps below the peak {}",
            r.account_value, floor, policy.max_bps, peak
        );
        self.enter_reducing(RuleId::Drawdown, detail)
    }

    /// Daily traded amount (C-MARGIN): our orders bought and sold more than
    /// `max_daily_traded` times the day base since that was set. Judged after
    /// the whole input, so that an order this fill completes is closed first
    /// and gets no cancel.
    fn judge_daily_traded(&mut self) -> Result<(), CoreFault> {
        let Some(d) = self.core.daily_traded().filter(|d| d.is_past()) else {
            return Ok(());
        };
        let detail = format!("traded {} since the day base was set, more than the limit {}", d.traded, d.limit);
        self.enter_reducing(RuleId::DailyTraded, detail)
    }

    /// Why the account numbers of a report cannot be judged, when the
    /// account maintenance-margin rule is on. Without the rule they are not
    /// looked at.
    fn account_mm_unusable(&self, r: &MarginReport) -> Option<String> {
        let rule_is_on = self.core.config.policy.margin.as_ref().is_some_and(|m| m.account_mm_rate_max_bps.is_some());
        if !rule_is_on {
            return None;
        }
        match &r.account_mm {
            None => Some("account_mm is missing: the policy sets account_mm_rate_max_bps".to_string()),
            Some(a) if a.maintenance.0 < 0 => {
                Some(format!("account_mm: maintenance margin {} is negative", a.maintenance))
            }
            Some(_) => None,
        }
    }

    /// Account maintenance margin (C-MARGIN, 계좌 유지증거금률): the
    /// maintenance margin of a cross-margin account is at or above
    /// `account_mm_rate_max_bps` of its margin balance.
    fn judge_account_mm(&mut self, r: &MarginReport) -> Result<(), CoreFault> {
        let Some(max_bps) = self.core.config.policy.margin.as_ref().and_then(|m| m.account_mm_rate_max_bps) else {
            return Ok(());
        };
        let Some(a) = r.account_mm.as_ref().filter(|a| account_mm_at_or_above(a, max_bps)) else {
            return Ok(());
        };
        let detail = format!(
            "account maintenance margin {} is at or above {} bps of the margin balance {}",
            a.maintenance, max_bps, a.margin_balance
        );
        self.enter_reducing(RuleId::AccountMm, detail)
    }

    /// MM buffer (C-MARGIN, 유지증거금 여유): an isolated position of a
    /// recorded report is close to liquidation. A cross position is not
    /// judged: its margin is the account's (the venue-setting hold names
    /// it).
    fn judge_mm_buffer(&mut self, r: &MarginReport) -> Result<(), CoreFault> {
        let Some(policy) = &self.core.config.policy.margin else {
            return Ok(());
        };
        let buffer_bps = policy.mm_buffer_bps;
        let Some(p) = position_under_the_mm_line(r, buffer_bps) else {
            return Ok(());
        };
        let detail = format!(
            "position {}: isolated margin {} is below the maintenance margin at maximum leverage {} plus {} bps of the position value {}",
            p.instrument, p.margin_used, p.max_leverage, buffer_bps, p.position_value
        );
        self.enter_reducing(RuleId::MmBuffer, detail)
    }

    /// Daily loss (C-MARGIN): the account value of a recorded report is more
    /// than `daily_loss_bps` below the day base.
    fn judge_daily_loss(&mut self, r: &MarginReport) -> Result<(), CoreFault> {
        let (Some(policy), Some(base)) = (&self.core.config.policy.margin, &self.core.margin.day_base) else {
            return Ok(());
        };
        let (base_value, value) = (i128::from(base.value.0), i128::from(r.account_value.0));
        let lost_too_much = (base_value - value) * ONE_IN_BPS > i128::from(policy.daily_loss_bps) * base_value;
        if !lost_too_much {
            return Ok(());
        }
        let detail = format!(
            "account value {} is more than {} bps below the day base {}",
            r.account_value, policy.daily_loss_bps, base.value
        );
        self.enter_reducing(RuleId::DailyLoss, detail)
    }

    /// Latches REDUCING for the whole account and, in the same input, asks
    /// to cancel every open plain order. An order with the venue's
    /// reduce-only flag is kept: it can only lower the position.
    fn enter_reducing(&mut self, rule: RuleId, detail: String) -> Result<(), CoreFault> {
        // Entered once: a second trigger emits nothing, and the rule that
        // tripped first stays recorded.
        if self.core.margin.reducing.is_some() {
            return Ok(());
        }
        self.emit(Event::ReducingEntered { rule, detail })?;
        // The latch is new, so a cancel that ran out of attempts earlier is
        // asked for again with a new budget.
        self.rule_cancel_plain_orders(rule, ExhaustedCancel::AskAgain, None)
    }

    /// Rule cancel: `rule` asks to cancel every open plain order that has
    /// no cancel request and, if `exhausted` says so, every one whose
    /// request used up its attempts; with `only`, only that strategy's
    /// orders. A reduce-only order is never asked for: it can only lower
    /// the position.
    fn rule_cancel_plain_orders(
        &mut self,
        rule: RuleId,
        exhausted: ExhaustedCancel,
        only: Option<&StrategyId>,
    ) -> Result<(), CoreFault> {
        for id in self.open_ids() {
            let Some(o) = self.core.orders.get(&id) else { continue };
            if only.is_some_and(|s| *s != o.strategy) {
                continue;
            }
            let is_plain = !o.reduce_only;
            let not_asked_yet = o.cancel.is_none();
            let asked_in_vain = exhausted == ExhaustedCancel::AskAgain && self.cancel_exhausted(id);
            if is_plain && (not_asked_yet || asked_in_vain) {
                self.emit(Event::CancelRequested {
                    order_id: id,
                    by: Actor::Rule(rule),
                })?;
                // Sent now if the venue has the order. An order still
                // waiting for its send result keeps the request, and the
                // cancel goes out when the venue acknowledges it.
                self.maybe_send_cancel(id)?;
            }
        }
        Ok(())
    }

    /// Sets the day base from a recorded report when there is none, or when
    /// the report belongs to a later UTC day than the base. Runs after the
    /// report was judged against the old base. A report of an earlier day
    /// never moves the base back.
    fn roll_day_base(&mut self, r: &MarginReport) -> Result<(), CoreFault> {
        let day = r.queried_at / DAY_US;
        if self.core.margin.day_base.as_ref().is_some_and(|base| day <= base.day) {
            return Ok(());
        }
        self.emit(Event::DayBaseSet {
            day,
            value: r.account_value,
            set_by: BaseSetBy::Report,
        })
    }

    fn on_link(&mut self, up: bool, session: u64, reason: &str) -> Result<(), CoreFault> {
        if up {
            // A session that does not advance is a stale or duplicated notice.
            if session <= self.core.link.session {
                return Ok(());
            }
            self.emit(Event::LinkChanged {
                up: true,
                session,
                reason: reason.to_string(),
            })?;
            for id in self.open_ids() {
                self.maybe_send_cancel(id)?;
            }
        } else if self.core.link.up && session >= self.core.link.session {
            // A notice about an older session says nothing about this one.
            let session = self.core.link.session;
            self.emit(Event::LinkChanged {
                up: false,
                session,
                reason: reason.to_string(),
            })?;
        }
        Ok(())
    }

    fn on_send_result(&mut self, id: OrderId, outcome: &SendOutcome) -> Result<(), CoreFault> {
        let Some(o) = self.core.orders.get(&id) else { return Ok(()) };
        let phase = o.phase;
        match outcome {
            SendOutcome::Placed { venue_oid, status } => {
                let s = OrderStatusIn {
                    session: self.unsessioned_evidence(o),
                    order_id: Some(id),
                    venue_oid: Some(venue_oid.clone()),
                    status: status.clone(),
                    source: EvidenceSource::SendResult,
                };
                self.on_status(&s)
            }
            SendOutcome::Rejected { reason } => {
                if phase == Phase::PendingSend {
                    self.emit(Event::OrderClosed {
                        order_id: id,
                        reason: CloseReason::RejectedByVenue { reason: reason.clone() },
                    })
                } else if phase != Phase::Closed {
                    self.raise(
                        MismatchKind::StatusConflict,
                        format!("order:{id}"),
                        format!("send result says rejected ({reason}) but the order was already acknowledged"),
                    )
                } else {
                    Ok(())
                }
            }
            SendOutcome::NotSent { reason } => {
                if phase == Phase::PendingSend {
                    self.emit(Event::OrderClosed {
                        order_id: id,
                        reason: CloseReason::NotSent { reason: reason.clone() },
                    })
                } else if phase != Phase::Closed {
                    self.raise(
                        MismatchKind::StatusConflict,
                        format!("order:{id}"),
                        format!("gateway says not sent ({reason}) but the order was already acknowledged"),
                    )
                } else {
                    Ok(())
                }
            }
            SendOutcome::Unknown { reason } => {
                if phase == Phase::PendingSend && o.doubt.is_none() {
                    self.emit(Event::OrderInDoubt {
                        order_id: id,
                        reason: DoubtReason::Transport,
                        detail: reason.clone(),
                    })?;
                    self.maybe_send_cancel(id)?;
                }
                Ok(())
            }
        }
    }

    fn on_cancel_result(&mut self, id: OrderId, attempt: u32, outcome: &CancelOutcome) -> Result<(), CoreFault> {
        let Some(o) = self.core.orders.get(&id) else { return Ok(()) };
        let Some(c) = &o.cancel else { return Ok(()) };
        if !c.inflight || c.attempts != attempt || o.is_closed() {
            return Ok(());
        }
        self.emit(Event::CancelOutcomeNoted {
            order_id: id,
            attempt,
            outcome: outcome.clone(),
        })?;
        self.flag_stuck_cancel(id)
    }

    fn flag_stuck_cancel(&mut self, id: OrderId) -> Result<(), CoreFault> {
        let max = self.core.config.policy.cancel_max_attempts;
        let Some(o) = self.core.orders.get(&id) else { return Ok(()) };
        let Some(c) = &o.cancel else { return Ok(()) };
        if o.phase == Phase::Working && !c.confirmed && !c.inflight && c.used() >= max {
            self.raise(
                MismatchKind::CancelStuck,
                format!("order:{id}"),
                format!("cancel not confirmed after {} attempts ({} in all); request it again or cancel at the venue", c.used(), c.attempts),
            )?;
        }
        Ok(())
    }

    /// The session to credit evidence with that carries none of its own (a
    /// send result, a fill): the current one if the link has not changed
    /// since the order was released for sending, otherwise none.
    fn unsessioned_evidence(&self, o: &Order) -> u64 {
        if self.core.link.up && o.send_session == self.core.link.session {
            self.core.link.session
        } else {
            0
        }
    }

    /// True if `v` is already the venue id of an order other than `id`.
    fn venue_oid_taken(&self, v: &VenueOrderId, id: OrderId) -> bool {
        self.core.by_venue_oid.get(v).is_some_and(|other| *other != id)
    }

    fn resolve(&self, order_id: Option<OrderId>, venue_oid: Option<&VenueOrderId>) -> Option<OrderId> {
        if let Some(id) = order_id {
            if self.core.orders.contains_key(&id) {
                return Some(id);
            }
        }
        venue_oid.and_then(|v| self.core.by_venue_oid.get(v).copied())
    }

    fn on_status(&mut self, s: &OrderStatusIn) -> Result<(), CoreFault> {
        let Some(id) = self.resolve(s.order_id, s.venue_oid.as_ref()) else {
            return Ok(());
        };
        let Some(o) = self.core.orders.get(&id) else { return Ok(()) };
        if o.is_closed() {
            // An order closed without ever being acknowledged was closed on
            // the belief that the venue does not have it. Evidence that it
            // does must not vanish: its reservation is gone.
            let never_acked = o.acked_at == 0;
            let believed_absent = matches!(
                o.close.as_ref().map(|c| &c.reason),
                Some(CloseReason::NotPlaced { .. } | CloseReason::NotSent { .. } | CloseReason::Manual { .. })
            );
            if never_acked && matches!(s.status.status, VenueStatus::Open) {
                return self.raise(
                    MismatchKind::OpenAfterClose,
                    format!("order:{id}"),
                    format!("order {id} was closed without ever being acknowledged, and the venue reports it open"),
                );
            }
            if never_acked && believed_absent {
                return self.raise(
                    MismatchKind::StatusConflict,
                    format!("order:{id}"),
                    format!("order {id} was closed as never placed, and the venue reports a status for it"),
                );
            }
            return Ok(());
        }
        if let (Some(known), Some(reported)) = (&o.venue_oid, &s.venue_oid) {
            if known != reported {
                return self.raise(
                    MismatchKind::StatusConflict,
                    format!("order:{id}"),
                    format!("venue order id {reported} reported for an order known as {known}"),
                );
            }
        }
        if let Some(v) = &s.venue_oid {
            if self.venue_oid_taken(v, id) {
                return self.raise(
                    MismatchKind::StatusConflict,
                    format!("order:{id}"),
                    format!("venue order id {v} reported for order {id} already belongs to another order"),
                );
            }
        }
        let fresh = self.core.link.up && s.session == self.core.link.session;
        if o.phase == Phase::PendingSend {
            self.emit(Event::OrderAcked {
                order_id: id,
                venue_oid: s.venue_oid.clone(),
                via: s.source,
                session: if fresh { s.session } else { 0 },
            })?;
            self.drain_parked(id)?;
        } else if o.venue_oid.is_none() {
            if let Some(v) = &s.venue_oid {
                self.emit(Event::VenueOidLearned {
                    order_id: id,
                    venue_oid: v.clone(),
                })?;
                self.drain_parked(id)?;
            }
        }

        let Some(o) = self.core.orders.get(&id) else { return Ok(()) };
        if o.is_closed() {
            return Ok(());
        }
        let qty = o.qty;
        let reported = match (&s.status.status, s.status.cum) {
            (VenueStatus::Filled, _) => qty,
            (_, Some(c)) => c,
            (_, None) => o.reported_cum,
        }
        .max(o.reported_cum);
        // Evidence counts towards resync only if it was gathered on the
        // current link session. Older evidence is still true and is applied.
        let session = if fresh { s.session } else { o.evidence_session };
        if session != o.evidence_session || reported != o.reported_cum || o.recheck {
            self.emit(Event::StatusNoted {
                order_id: id,
                session,
                reported_cum: reported,
                venue_ts: s.status.venue_ts,
            })?;
        }

        match &s.status.status {
            VenueStatus::Open => {}
            VenueStatus::Filled => self.on_terminal(id, VenueFinal::Filled, "", Some(qty), s.status.venue_ts)?,
            VenueStatus::Canceled { reason } => {
                self.on_terminal(id, VenueFinal::Canceled, reason, s.status.cum, s.status.venue_ts)?
            }
            VenueStatus::Rejected { reason } => {
                self.on_terminal(id, VenueFinal::Rejected, reason, Some(Qty::ZERO), s.status.venue_ts)?
            }
        }
        self.maybe_send_cancel(id)
    }

    fn on_terminal(
        &mut self,
        id: OrderId,
        kind: VenueFinal,
        reason: &str,
        final_cum: Option<Qty>,
        venue_ts: Ts,
    ) -> Result<(), CoreFault> {
        let Some(o) = self.core.orders.get(&id) else { return Ok(()) };
        if o.is_closed() {
            return Ok(());
        }
        match &o.terminal {
            None => {
                self.emit(Event::VenueTerminal {
                    order_id: id,
                    kind,
                    reason: reason.to_string(),
                    final_cum,
                    venue_ts,
                })?;
            }
            Some(t) => match (t.final_cum, final_cum) {
                // A later report that adds the final quantity refines the
                // earlier one.
                (None, Some(_)) => {
                    self.emit(Event::VenueTerminal {
                        order_id: id,
                        kind: t.kind,
                        reason: t.reason.clone(),
                        final_cum,
                        venue_ts: t.venue_ts,
                    })?;
                }
                (Some(a), Some(b)) if a != b => {
                    self.raise(
                        MismatchKind::StatusConflict,
                        format!("order:{id}"),
                        format!("terminal reports disagree on final quantity: {a} then {b}"),
                    )?;
                }
                _ => {}
            },
        }
        self.try_close(id)
    }

    /// Closes an order that has terminal evidence once the booked fills
    /// account for everything the venue filled.
    fn try_close(&mut self, id: OrderId) -> Result<(), CoreFault> {
        let Some(o) = self.core.orders.get(&id) else { return Ok(()) };
        let Some(t) = &o.terminal else { return Ok(()) };
        if o.is_closed() {
            return Ok(());
        }
        let synced = self.core.sync.fills_up_to >= t.venue_ts;
        let reason = match t.kind {
            VenueFinal::Filled => CloseReason::Filled,
            // A venue that does not say "filled" reliably reports every
            // terminal state the same way; the booked fills tell which it was.
            VenueFinal::Canceled if o.cum_qty == o.qty => CloseReason::Filled,
            VenueFinal::Canceled => CloseReason::Canceled {
                venue_reason: t.reason.clone(),
            },
            VenueFinal::Rejected => CloseReason::RejectedByVenue {
                reason: t.reason.clone(),
            },
        };
        let (cum, flagged) = (o.cum_qty, t.missing_fills_flagged);
        match t.final_cum {
            Some(f) if cum == f => self.emit(Event::OrderClosed { order_id: id, reason }),
            Some(f) if cum > f => {
                self.raise(
                    MismatchKind::CumExceedsFinal,
                    format!("order:{id}"),
                    format!("booked fills {cum} exceed the venue's final quantity {f}"),
                )?;
                self.emit(Event::OrderClosed { order_id: id, reason })
            }
            Some(f) => {
                if synced && !flagged {
                    self.raise(
                        MismatchKind::MissingFills,
                        format!("order:{id}"),
                        format!("venue reports {f} filled; only {cum} found in fills up to the terminal time"),
                    )?;
                    self.emit(Event::MissingFillsFlagged { order_id: id })?;
                }
                Ok(())
            }
            None if synced => self.emit(Event::OrderClosed { order_id: id, reason }),
            None => Ok(()),
        }
    }

    fn on_not_found(&mut self, id: OrderId, queried_at: Ts) -> Result<(), CoreFault> {
        let policy = &self.core.config.policy;
        let Some(o) = self.core.orders.get(&id) else { return Ok(()) };
        if matches!(o.phase, Phase::Working | Phase::Closing) {
            // An answer to a query made before the acknowledgement, or so
            // soon after it that a lagging query node may not have seen the
            // order yet, says nothing.
            if queried_at < o.acked_at.saturating_add(policy.absence_margin_us) {
                return Ok(());
            }
            // The venue acknowledged this order once and now does not know
            // it. Nothing can be concluded about its fills, so it is not
            // closed; the operator has to look. Without this notice the
            // order would only show as a re-confirmation that never ends.
            return self.raise(
                MismatchKind::StatusConflict,
                format!("order:{id}"),
                format!("the venue no longer knows order {id}, which it had acknowledged (queried at {queried_at})"),
            );
        }
        if o.phase != Phase::PendingSend || o.doubt.is_none() || !policy.venue_enforces_expiry {
            return Ok(());
        }
        let Some(threshold) = o.expires_at.checked_add(policy.absence_margin_us) else {
            return Ok(());
        };
        if queried_at < threshold {
            return Ok(());
        }
        let needed = policy.absence_not_found_needed;
        let margin = policy.absence_margin_us;
        let (expires_at, absence) = (o.expires_at, o.absence);
        if needed > 1 {
            // Each counted answer must be asked at least the absence margin
            // after the one before: two answers to one query, or to two
            // queries a moment apart, may see one short-lived state of the
            // venue and are one answer.
            if absence.is_some_and(|a| queried_at < a.last_queried_at.saturating_add(margin)) {
                return Ok(());
            }
            self.emit(Event::AbsenceNoted { order_id: id, queried_at })?;
            if absence.map_or(0, |a| a.count) + 1 < needed {
                return Ok(());
            }
        }
        // With one answer the text stays as it was, so the journal of a
        // Hyperliquid run keeps its bytes.
        let evidence = if needed > 1 {
            format!(
                "not found by client id {needed} times; last queried at {queried_at}, after send expiry {expires_at} plus margin {margin}"
            )
        } else {
            format!("not found by client id; queried at {queried_at}, after send expiry {expires_at} plus margin {margin}")
        };
        self.emit(Event::OrderClosed {
            order_id: id,
            reason: CloseReason::NotPlaced { evidence },
        })
    }

    fn on_fill(&mut self, f: &FillIn) -> Result<(), CoreFault> {
        if f.qty.0 <= 0 {
            return Ok(());
        }
        // Duplicate: already booked, or already waiting.
        if self.core.seen_fills.contains_key(&f.key) || self.core.parked_fills.iter().any(|p| p.fill.key == f.key) {
            return Ok(());
        }
        // Re-delivery of a fill from before the floor: by the gateway's
        // fill-sync contract it was delivered, and booked, long ago.
        if f.venue_ts < self.core.fill_floor {
            return Ok(());
        }
        match self.resolve(f.order_id, f.venue_oid.as_ref()) {
            Some(id) => self.book_fill(id, f),
            None => {
                // The fill may belong to an order of ours whose venue id is
                // not known yet (its send result has not arrived).
                let may_be_ours = f.order_id.is_none()
                    && self
                        .core
                        .open
                        .iter()
                        .filter_map(|id| self.core.orders.get(id))
                        .any(|o| o.venue_oid.is_none() && o.instrument == f.instrument && o.side == f.side);
                if may_be_ours {
                    if (self.core.parked_fills.len() as u64) < u64::from(self.core.config.policy.max_parked_fills) {
                        return self.emit(Event::FillParked { fill: f.clone() });
                    }
                    self.raise(
                        MismatchKind::ParkedFillOverflow,
                        "parked".into(),
                        "too many fills waiting for their order to be identified".into(),
                    )?;
                }
                self.book_external(f, "fill for an order this instance does not know")
            }
        }
    }

    /// Whether an execution key was already recorded, or its venue time is
    /// below the fill floor (a re-delivery by the fill-sync contract).
    fn execution_seen(&self, key: &FillKey, venue_ts: Ts) -> bool {
        self.core.seen_fills.contains_key(key)
            || self.core.parked_fills.iter().any(|p| &p.fill.key == key)
            || venue_ts < self.core.fill_floor
    }

    fn on_funding(&mut self, f: &FundingIn) -> Result<(), CoreFault> {
        if self.execution_seen(&f.key, f.venue_ts) {
            return Ok(());
        }
        self.emit(Event::FundingBooked { funding: f.clone() })
    }

    fn on_venue_change(&mut self, c: &VenuePositionChangeIn) -> Result<(), CoreFault> {
        if c.qty.0 == 0 || self.execution_seen(&c.key, c.venue_ts) {
            return Ok(());
        }
        let after = self.core.account_book(&c.instrument).pos.checked_add(c.qty);
        let un_after = self
            .core
            .unattributed
            .get(&c.instrument)
            .map(|b| b.pos)
            .unwrap_or_default()
            .checked_add(c.qty);
        if after.is_none() || un_after.is_none() {
            // Not booked: the operator has to look, as for any other change.
            return self.raise(
                MismatchKind::VenuePositionChange,
                format!("instrument:{}", c.instrument),
                format!("the venue changed the position by {} (key {}), which overflows the booked position", c.qty, c.key),
            );
        }
        self.emit(Event::VenuePositionChanged { change: c.clone() })?;
        self.raise(
            MismatchKind::VenuePositionChange,
            format!("instrument:{}", c.instrument),
            format!(
                "the venue changed the position by {} ({:?}, key {}); the next positions answer sets it",
                c.qty, c.kind, c.key
            ),
        )
    }

    fn on_unclassified(
        &mut self,
        key: &FillKey,
        instrument: &InstrumentId,
        exec_type: &str,
        detail: &str,
        venue_ts: Ts,
    ) -> Result<(), CoreFault> {
        // Its own set: a later delivery of the same key as a fill (a
        // gateway that learned the kind) must still be booked.
        if self.core.seen_unclassified.contains_key(key) || venue_ts < self.core.fill_floor {
            return Ok(());
        }
        self.emit(Event::UnclassifiedExecutionNoted {
            key: key.clone(),
            instrument: instrument.clone(),
            exec_type: exec_type.to_string(),
            detail: detail.to_string(),
            venue_ts,
        })?;
        self.raise(
            MismatchKind::UnclassifiedExecution,
            format!("instrument:{instrument}"),
            format!("execution {key} of a kind the gateway does not know: {exec_type}; {detail}"),
        )
    }

    fn book_external(&mut self, f: &FillIn, why: &str) -> Result<(), CoreFault> {
        self.emit(Event::ExternalFillBooked { fill: f.clone() })?;
        // One entry per instrument while it is unacknowledged, however many
        // fills follow: each fill is its own journal record and is in the
        // unattributed ledger, so nothing is lost by not listing them all.
        self.raise(
            MismatchKind::ExternalFill,
            format!("instrument:{}", f.instrument),
            format!(
                "{why}: {:?} {} {} @ {} (fill {}; later external fills on this instrument are booked without a new entry)",
                f.side, f.qty, f.instrument, f.px, f.key
            ),
        )
    }

    fn book_fill(&mut self, id: OrderId, f: &FillIn) -> Result<(), CoreFault> {
        // Duplicates were already dropped by `on_fill`; a parked fill reaches
        // this point once, when it is unparked.
        let Some(o) = self.core.orders.get(&id) else { return Ok(()) };
        if o.instrument != f.instrument || o.side != f.side {
            self.raise(
                MismatchKind::FillFieldConflict,
                format!("order:{id}"),
                format!("fill {} names order {id} but its instrument or side differs", f.key),
            )?;
            return self.emit(Event::ExternalFillBooked { fill: f.clone() });
        }
        let was_closed = o.is_closed();
        // A venue order id that already belongs to another order is not
        // adopted; the fill itself is booked to the order it names.
        let mut venue_oid = f.venue_oid.clone();
        if venue_oid.as_ref().is_some_and(|v| self.venue_oid_taken(v, id)) {
            self.raise(
                MismatchKind::StatusConflict,
                format!("order:{id}"),
                format!("fill {} pairs order {id} with a venue order id that belongs to another order", f.key),
            )?;
            venue_oid = None;
        }
        let Some(o) = self.core.orders.get(&id) else { return Ok(()) };
        let mut identified = false;
        if o.phase == Phase::PendingSend {
            let session = self.unsessioned_evidence(o);
            identified = venue_oid.is_some();
            self.emit(Event::OrderAcked {
                order_id: id,
                venue_oid,
                via: EvidenceSource::Fill,
                session,
            })?;
        } else if o.venue_oid.is_none() && !was_closed {
            if let Some(v) = venue_oid {
                identified = true;
                self.emit(Event::VenueOidLearned {
                    order_id: id,
                    venue_oid: v,
                })?;
            }
        }
        self.emit(Event::FillBooked {
            order_id: id,
            key: f.key.clone(),
            qty: f.qty,
            px: f.px,
            fee: f.fee,
            venue_ts: f.venue_ts,
            is_maker: f.is_maker,
            recv_ns: f.recv_ns,
        })?;
        if identified {
            // Fills that named only this venue order id were waiting for it.
            self.drain_parked(id)?;
        }
        let Some(o) = self.core.orders.get(&id) else { return Ok(()) };
        let (cum, qty, has_terminal) = (o.cum_qty, o.qty, o.terminal.is_some());
        if cum > qty {
            self.raise(
                MismatchKind::Overfill,
                format!("order:{id}"),
                format!("booked fills {cum} exceed the order quantity {qty}"),
            )?;
        }
        if was_closed {
            return self.raise(
                MismatchKind::FillAfterClose,
                format!("order:{id}"),
                format!("fill {} of {} booked on closed order {id}", f.key, f.qty),
            );
        }
        if !has_terminal && cum >= qty {
            // The booked fills alone prove the order is complete.
            self.emit(Event::VenueTerminal {
                order_id: id,
                kind: VenueFinal::Filled,
                reason: "booked fills reached the order quantity".into(),
                final_cum: Some(qty),
                venue_ts: f.venue_ts,
            })?;
        }
        self.try_close(id)?;
        self.maybe_send_cancel(id)
    }

    /// Books parked fills that belong to an order whose venue id was just
    /// learned.
    fn drain_parked(&mut self, id: OrderId) -> Result<(), CoreFault> {
        let Some(v) = self.core.orders.get(&id).and_then(|o| o.venue_oid.clone()) else {
            return Ok(());
        };
        let matching: Vec<FillIn> = self
            .core
            .parked_fills
            .iter()
            .filter(|p| p.fill.venue_oid.as_ref() == Some(&v))
            .map(|p| p.fill.clone())
            .collect();
        for f in matching {
            self.emit(Event::FillUnparked { key: f.key.clone() })?;
            self.book_fill(id, &f)?;
        }
        Ok(())
    }

    fn on_fills_synced(&mut self, session: u64, up_to: Ts) -> Result<(), CoreFault> {
        if !self.core.link.up || session != self.core.link.session {
            return Ok(());
        }
        if self.core.sync.fills_session != session || up_to > self.core.sync.fills_up_to {
            self.emit(Event::FillsSynced { session, up_to })?;
        }
        for id in self.open_ids() {
            self.try_close(id)?;
        }
        Ok(())
    }

    fn on_open_orders(&mut self, session: u64, queried_at: Ts, orders: &[VenueOpenOrder]) -> Result<(), CoreFault> {
        if !self.core.link.up || session != self.core.link.session {
            return Ok(());
        }
        for vo in orders {
            // The venue's list may not carry our client id; an order whose
            // venue id we already know is still recognised as ours.
            let known = self
                .resolve(vo.order_id, Some(&vo.venue_oid))
                .and_then(|id| self.core.orders.get(&id));
            match known {
                Some(o) if o.is_closed() => {
                    // Only a snapshot taken after the close contradicts it.
                    let closed_at = o.close.as_ref().map(|c| c.at).unwrap_or(0);
                    if closed_at < queried_at {
                        let id = o.id;
                        self.raise(
                            MismatchKind::OpenAfterClose,
                            format!("venue:{}", vo.venue_oid),
                            format!("order {id} is closed here but open at the venue"),
                        )?;
                    }
                }
                Some(o) => {
                    let (id, qty) = (o.id, o.qty);
                    let cum = vo.remaining.filter(|r| *r <= qty).map(|r| Qty(qty.0 - r.0));
                    self.on_status(&OrderStatusIn {
                        session,
                        order_id: Some(id),
                        venue_oid: Some(vo.venue_oid.clone()),
                        status: StatusIn {
                            status: VenueStatus::Open,
                            cum,
                            venue_ts: 0,
                        },
                        source: EvidenceSource::Query,
                    })?;
                }
                None if vo.order_id.is_some() => {
                    self.raise(
                        MismatchKind::OrphanOrder,
                        format!("venue:{}", vo.venue_oid),
                        format!(
                            "open order with this instance's client id is unknown here: {:?} {}",
                            vo.side, vo.instrument
                        ),
                    )?;
                }
                None => {
                    // The list may not carry our client id. An order of ours
                    // whose venue id is not known yet could be this one; the
                    // next sweep sees it identified, or flags it then.
                    let may_be_ours = self
                        .core
                        .open
                        .iter()
                        .filter_map(|id| self.core.orders.get(id))
                        .any(|o| o.venue_oid.is_none() && o.instrument == vo.instrument && o.side == vo.side);
                    if may_be_ours {
                        continue;
                    }
                    self.raise(
                        MismatchKind::ForeignOrder,
                        format!("venue:{}", vo.venue_oid),
                        format!(
                            "open order not placed by this instance: {:?} {}",
                            vo.side, vo.instrument
                        ),
                    )?;
                }
            }
        }
        // An order acknowledged before the sweep was requested and absent
        // from it is no longer open at the venue, or the stream missed
        // something. Either way its status has to be asked for.
        for id in self.open_ids() {
            let Some(o) = self.core.orders.get(&id) else { continue };
            let listed = orders
                .iter()
                .any(|vo| vo.order_id == Some(id) || o.venue_oid.as_ref() == Some(&vo.venue_oid));
            if o.phase == Phase::Working && !o.recheck && !listed && o.acked_at < queried_at {
                self.emit(Event::OrderRecheck { order_id: id })?;
            }
        }
        if self.core.sync.open_orders_session != session {
            self.emit(Event::OpenOrdersSwept { session })?;
        }
        Ok(())
    }

    /// Compares venue positions with the account books.
    ///
    /// The venue position must lie in `[pos - sell_open, pos + buy_open]`:
    /// fills that happened but are not booked yet are covered by the open
    /// reservations. The comparison is skipped if a fill was booked after the
    /// query was sent, because the snapshot may predate that fill.
    fn on_positions(&mut self, session: u64, queried_at: Ts, positions: &[VenuePosition]) -> Result<(), CoreFault> {
        if !self.core.link.up || session != self.core.link.session {
            return Ok(());
        }
        if self.core.last_fill_at >= queried_at {
            return Ok(());
        }
        let mut clean = true;
        // An instrument whose position the venue changed takes the venue's
        // quantity from the first answer asked after the change while no
        // fill of ours can still be on its way: no open quantity and no
        // parked fill on it. Otherwise a fill that arrives after the answer
        // would be counted twice. Until then it is range-checked below.
        let waiting: Vec<(InstrumentId, Ts)> =
            self.core.venue_change_wait.iter().map(|(i, t)| (i.clone(), *t)).collect();
        for (i, changed_at) in waiting {
            if queried_at <= changed_at {
                continue;
            }
            let book = self.core.account_book(&i);
            let parked = self.core.parked_fills.iter().any(|p| p.fill.instrument == i);
            if book.buy_open.0 != 0 || book.sell_open.0 != 0 || parked {
                continue;
            }
            let venue = positions.iter().find(|p| p.instrument == i).map(|p| p.qty).unwrap_or_default();
            let booked = self.core.account_book(&i).pos;
            // A difference that does not fit is left to the range check.
            let Some(delta) = venue.0.checked_sub(booked.0).map(SQty) else {
                continue;
            };
            if delta.0 == 0 {
                self.emit(Event::VenueChangeSettled { instrument: i })?;
            } else {
                self.emit(Event::PositionAdjusted {
                    instrument: i,
                    ledger: Ledger::Unattributed,
                    delta,
                    note: format!("venue position {venue} after a venue change; the journal had {booked}"),
                    reason: AdjustReason::SnapshotAfterVenueChange,
                })?;
            }
        }
        let mut instruments: Vec<InstrumentId> = self.core.config.instruments.keys().cloned().collect();
        for p in positions {
            if !instruments.contains(&p.instrument) {
                instruments.push(p.instrument.clone());
            }
        }
        for i in instruments {
            let venue = positions
                .iter()
                .find(|p| p.instrument == i)
                .map(|p| p.qty.0)
                .unwrap_or(0);
            if !self.core.config.instruments.contains_key(&i) {
                if venue != 0 {
                    clean = false;
                    self.raise(
                        MismatchKind::ForeignPosition,
                        format!("instrument:{i}"),
                        format!("venue position {} on an instrument that is not configured", SQty(venue)),
                    )?;
                }
                continue;
            }
            let b = self.core.account_book(&i);
            let (lo, hi) = (b.lower().unwrap_or(i64::MIN), b.upper().unwrap_or(i64::MAX));
            if venue < lo || venue > hi {
                clean = false;
                self.raise(
                    MismatchKind::PositionOutOfRange,
                    format!("instrument:{i}"),
                    format!(
                        "venue position {} outside the reachable range [{}, {}] (booked {})",
                        SQty(venue),
                        SQty(lo),
                        SQty(hi),
                        b.pos
                    ),
                )?;
            }
        }
        if clean && self.core.sync.positions_session != session {
            self.emit(Event::PositionsVerified { session })?;
        }
        Ok(())
    }

    // ---- time -------------------------------------------------------------

    /// Stale cancel (C-MARGIN): no margin report was accepted for longer
    /// than `stale_cancel_us`. Every open plain order that has no cancel
    /// request gets one, once. Nothing latches: the next recorded report
    /// ends it.
    fn stale_cancel(&mut self) -> Result<(), CoreFault> {
        let Some(policy) = &self.core.config.policy.margin else {
            return Ok(());
        };
        // With the link down a cancel cannot be sent, and no report can
        // arrive: nothing is asked for.
        if !self.core.link.up {
            return Ok(());
        }
        // Measured from the query time of the last recorded report, or from
        // the moment the current link session came up when that is later.
        let margin = &self.core.margin;
        let last_report_at = margin.report.as_ref().map(|r| r.queried_at);
        let Some(blind_since) = last_report_at.max(margin.link_up_at) else {
            return Ok(());
        };
        let blind_for = self.at.saturating_sub(blind_since);
        if blind_for <= policy.stale_cancel_us {
            return Ok(());
        }
        // One request per order: this runs on every tick, and a cancel
        // that ran out of attempts is already with the operator.
        self.rule_cancel_plain_orders(RuleId::MarginStale, ExhaustedCancel::Leave, None)
    }

    fn tick(&mut self) -> Result<(), CoreFault> {
        let policy = self.core.config.policy.clone();
        for id in self.open_ids() {
            let Some(o) = self.core.orders.get(&id) else { continue };
            if o.phase == Phase::PendingSend
                && o.doubt.is_none()
                && self.at.saturating_sub(o.accepted_at) >= policy.send_result_timeout_us
            {
                self.emit(Event::OrderInDoubt {
                    order_id: id,
                    reason: DoubtReason::NoResult,
                    detail: "no send result reached the core in time".into(),
                })?;
            }
            // A cancel whose result never arrives must not stay in flight for
            // ever: after the same time a send is given, it counts as unknown.
            let lost = self
                .core
                .orders
                .get(&id)
                .and_then(|o| o.cancel.as_ref())
                .filter(|c| c.inflight && self.at.saturating_sub(c.last_attempt_at) >= policy.send_result_timeout_us)
                .map(|c| c.attempts);
            if let Some(attempt) = lost {
                self.emit(Event::CancelOutcomeNoted {
                    order_id: id,
                    attempt,
                    outcome: CancelOutcome::Unknown {
                        reason: "no cancel result reached the core in time".into(),
                    },
                })?;
                self.flag_stuck_cancel(id)?;
            }
            self.maybe_send_cancel(id)?;
        }
        self.stale_cancel()?;
        self.monitor_tick()?;

        // A parked fill is given up as external when no order of ours could
        // still turn out to own it, or when it has waited too long.
        let overdue: Vec<(FillIn, &'static str)> = self
            .core
            .parked_fills
            .iter()
            .filter_map(|p| {
                let candidate = self
                    .core
                    .open
                    .iter()
                    .filter_map(|id| self.core.orders.get(id))
                    .any(|o| o.venue_oid.is_none() && o.instrument == p.fill.instrument && o.side == p.fill.side);
                if !candidate {
                    Some((p.fill.clone(), "fill that no order of this instance can own"))
                } else if self.at.saturating_sub(p.parked_at) >= policy.unmatched_fill_wait_us {
                    Some((p.fill.clone(), "fill whose order was not identified in time"))
                } else {
                    None
                }
            })
            .collect();
        for (f, why) in overdue {
            self.emit(Event::FillUnparked { key: f.key.clone() })?;
            self.book_external(&f, why)?;
        }

        if self.at.saturating_sub(self.core.last_purge_at) >= policy.purge_interval_us {
            let order_ids: Vec<OrderId> = self
                .core
                .orders
                .values()
                .filter(|o| {
                    let Some(c) = &o.close else { return false };
                    // An idempotency key may be forgotten only after its
                    // request has expired, so a late duplicate is refused as
                    // expired instead of creating a second order.
                    self.at >= c.at.saturating_add(policy.closed_retention_us)
                        && self.at >= o.expires_at.saturating_add(policy.dedup_grace_us)
                })
                .map(|o| o.id)
                .collect();
            let cutoff = self.at.saturating_sub(policy.closed_retention_us);
            // The floor follows the fill-sync watermark, never the wall
            // clock: only fills known to be complete may be forgotten.
            let fill_floor = self
                .core
                .sync
                .fills_up_to
                .saturating_sub(policy.fill_dedup_retention_us)
                .max(self.core.fill_floor);
            self.emit(Event::Purged {
                order_ids,
                cutoff,
                fill_floor,
            })?;
        }
        Ok(())
    }
}

/// The whole, 100 %, in basis points. A comparison of the form
/// `a x ONE_IN_BPS > b x bps` is `a > b x bps / 10 000` without a division.
const ONE_IN_BPS: i128 = 10_000;

/// What a rule cancel does with an order whose earlier cancel request used
/// up its attempts.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ExhaustedCancel {
    /// A new request, with a new budget of attempts.
    AskAgain,
    /// Nothing: the stuck cancel stays as it is.
    Leave,
}

/// The furthest position the book can reach on `side` if `qty` more is
/// accepted: `pos + buy_open + qty` for a buy, `pos - sell_open - qty` for a
/// sell. `None` on overflow.
fn reach_after(b: &Book, side: Side, qty: Qty) -> Option<i64> {
    match side {
        Side::Buy => b.upper()?.checked_add(qty.0),
        Side::Sell => b.lower()?.checked_sub(qty.0),
    }
}

/// Whether the account's maintenance margin is at or above `max_bps` of its
/// margin balance: `maintenance × 10 000 ≥ max_bps × balance`, nothing
/// divided. A balance of zero or below with any maintenance margin is at or
/// above every limit; without maintenance margin nothing is.
fn account_mm_at_or_above(a: &AccountMm, max_bps: u32) -> bool {
    let (maintenance, balance) = (i128::from(a.maintenance.0), i128::from(a.margin_balance.0));
    // Each product is below 2^63 × 2^32: it fits.
    maintenance > 0 && maintenance * ONE_IN_BPS >= i128::from(max_bps) * balance
}

/// The first position of the report that the MM-buffer rule judges and
/// finds under its line. Judged: isolated, with a position value above
/// zero.
fn position_under_the_mm_line(r: &MarginReport, buffer_bps: u32) -> Option<&MarginPosition> {
    let judged = |p: &&MarginPosition| p.leverage_type == LeverageType::Isolated && p.position_value.0 > 0;
    r.positions.iter().filter(judged).find(|p| mm_buffer_is_used_up(p, buffer_bps))
}

/// Whether the margin of a position is below (maintenance margin rate +
/// `buffer_bps`) of its value. The maintenance margin rate is 1 / (2 ×
/// maximum leverage); both sides are multiplied by 2 × maximum leverage ×
/// 10 000, so nothing is divided. For a position value above zero only.
fn mm_buffer_is_used_up(p: &MarginPosition, buffer_bps: u32) -> bool {
    let (margin, value) = (i128::from(p.margin_used.0), i128::from(p.position_value.0));
    let twice_max_leverage = 2 * i128::from(p.max_leverage);
    // At most 2^63 × 2^33 × 2^14: it fits.
    let scaled_margin = margin * twice_max_leverage * ONE_IN_BPS;
    // The factor is below 2^66. The product with a value above zero can
    // pass the largest i128 only upwards, and is then above every scaled
    // margin.
    match value.checked_mul(ONE_IN_BPS + twice_max_leverage * i128::from(buffer_bps)) {
        Some(scaled_line) => scaled_margin < scaled_line,
        None => true,
    }
}
