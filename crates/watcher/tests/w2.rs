//! W2 positions (C-WATCH part 6, U19a6), on the engine rig: the model
//! venue, the test journal and a manual clock. W1 and W2 rounds are every
//! 1 s, `min_age_ms` is 2 s.

#![allow(clippy::unwrap_used)]

mod common;

use common::ev;
use common::rig::*;
use serde_json::{Value, json};
use watcher::engine::Check;
use watcher::rest::RestError;
use watcher::w2::{PATH, W2};
use watcher::w4::W4;

/// A rig that runs W2 beside W1.
fn rig(name: &str) -> Rig {
    let mut r = Rig::new(name);
    r.engine.add_check(Box::new(W2::default()), 1000);
    r
}

/// `position_adjusted` of `instrument` by `delta`.
fn adj(instrument: &str, delta: &str) -> Value {
    ev(
        "position_adjusted",
        json!({"delta": delta, "instrument": instrument, "ledger": "unattributed", "note": "t"}),
    )
}

/// `external_fill_booked` of one buy of `qty`.
fn ext(key: &str, instrument: &str, qty: &str, venue_ts_us: u64) -> Value {
    ev(
        "external_fill_booked",
        json!({"fill": {"fee": "0", "instrument": instrument, "key": key, "order_id": null,
            "px": "100", "qty": qty, "side": "buy", "venue_oid": null, "venue_ts": venue_ts_us}}),
    )
}

/// The model venue fills one buy every 200 ms in `(from, to]` (size and
/// `updatedTime` move), and the test journal books each fill 300 ms later
/// (판단(모델 아님)); the engine is polled every 100 ms from `start` to
/// `until`. Returns the venue size at the end.
fn fills(r: &mut Rig, mut size: u64, (from, to): (u64, u64), start: u64, until: u64) -> u64 {
    for t in (start..=until).step_by(100) {
        if t > from && t <= to && (t - from) % 200 == 0 {
            size += 1;
            r.venue.positions = vec![pos("BTCUSDT", "Buy", &size.to_string(), Some(t))];
        }
        let made = t.wrapping_sub(300);
        if t >= from + 300 && made > from && made <= to && (made - from) % 200 == 0 {
            r.write(
                t,
                &[ext(&format!("BTCUSDT:{made}"), "BTCUSDT", "1", made * 1000)],
            );
        }
        r.at(t);
    }
    size
}

fn detail(symbol: &str, venue: &str, journal: &str, age: &str) -> String {
    format!("W2 position {symbol}: venue {venue}, journal {journal}; seen 2 rounds, {age}")
}

fn w2_mismatches(r: &Rig) -> Vec<(u64, String)> {
    r.mismatches
        .iter()
        .filter(|m| m.1 == Check::W2)
        .map(|m| (m.0, m.2.clone()))
        .collect()
}

fn unreadable(r: &Rig) -> Option<f64> {
    let l = [("endpoint", PATH), ("class", "unreadable")];
    r.metrics.get("watcher_request_errors_total", &l)
}

#[test]
fn a_venue_position_in_a_symbol_the_journal_never_changed_is_confirmed_on_the_second_round() {
    let mut r = rig("w2-never-changed");
    // No journal change time and no venue time (no updatedTime, the size
    // found at the first round): both unknown, taken as old.
    r.venue.positions = vec![pos("ETHUSDT", "Sell", "0.5", None)];
    r.at(T0);
    assert_eq!(r.engine.success(Check::W2), Some(T0));
    assert_eq!(r.gauge("watcher_differences", "W2"), Some(1.0));
    assert!(w2_mismatches(&r).is_empty());
    r.at(T0 + 1000);
    let want = detail("ETHUSDT", "-0.5", "0", "change time unknown");
    assert_eq!(w2_mismatches(&r), vec![(T0 + 1000, want)]);
    assert_eq!(r.gauge("watcher_mismatches_total", "W2"), Some(1.0));
    assert_eq!(r.gauge("watcher_mismatch_active", "W2"), Some(1.0));
    assert_eq!(r.engine.success(Check::W2), Some(T0 + 1000));
    // The request: linear USDT, 200 a page.
    let (path, params) = r.venue.requests.iter().find(|q| q.0 == PATH).unwrap();
    assert_eq!(*path, "/v5/position/list");
    let want: Vec<(&str, String)> = vec![
        ("category", "linear".into()),
        ("settleCoin", "USDT".into()),
        ("limit", "200".into()),
    ];
    assert_eq!(params, &want);
}

#[test]
fn a_changing_difference_restarts_the_count() {
    let mut r = rig("w2-changing");
    // ETHUSDT: a journal position the venue never lists.
    r.write(T0 - 60_000, &[adj("BTCUSDT", "1"), adj("ETHUSDT", "2")]);
    r.venue.positions = vec![pos("BTCUSDT", "Buy", "2", Some(T0 - 60_000))];
    r.at(T0);
    // Another value at the next round: a new identity, pending again.
    r.venue.positions = vec![pos("BTCUSDT", "Buy", "3", Some(T0 - 10_000))];
    r.at(T0 + 1000);
    let eth = detail("ETHUSDT", "0", "2", "journal entry 61.0 s old");
    assert_eq!(w2_mismatches(&r), vec![(T0 + 1000, eth.clone())]);
    assert_eq!(r.engine.success(Check::W2), Some(T0 + 1000));
    r.at(T0 + 2000);
    let btc = detail("BTCUSDT", "3", "1", "journal entry 12.0 s old");
    // Confirmed at T0 + 2 s; its send waits for the hold the first send
    // set (U19a7).
    assert_eq!(r.confirmed, vec![(T0 + 1000, eth.clone()), (T0 + 2000, btc)]);
    assert_eq!(w2_mismatches(&r), vec![(T0 + 1000, eth)]);
    // Agreement ends both.
    r.write(T0 + 2100, &[adj("BTCUSDT", "2"), adj("ETHUSDT", "-2")]);
    r.at(T0 + 3000);
    assert_eq!(r.gauge("watcher_differences", "W2"), Some(0.0));
    // BTCUSDT's is still owed: confirmed under the hold, not yet sent.
    assert_eq!(r.gauge("watcher_mismatch_active", "W2"), Some(1.0));
    assert_eq!(r.gauge("watcher_mismatches_total", "W2"), Some(2.0));
    assert_eq!(r.engine.success(Check::W2), Some(T0 + 3000));
}

#[test]
fn hedge_mode_rows_are_unreadable() {
    let mut r = rig("w2-hedge");
    // Two rows of one symbol (hedge mode), on one page and across pages.
    r.venue.positions = vec![
        pos("BTCUSDT", "Buy", "1", None),
        pos("BTCUSDT", "Sell", "1", None),
    ];
    r.at(T0);
    assert_eq!(r.engine.success(Check::W2), None);
    assert_eq!(unreadable(&r), Some(1.0));
    assert_eq!(
        r.lines_with("round failed: /v5/position/list: unreadable: two rows for BTCUSDT"),
        1
    );
    let mut rows: Vec<Value> = (0..200)
        .map(|i| pos(&format!("S{i}USDT"), "Buy", "1", None))
        .collect();
    rows.push(pos("S7USDT", "Sell", "2", None));
    r.venue.positions = rows;
    r.at(T0 + 1000);
    assert_eq!(unreadable(&r), Some(2.0));
    assert_eq!(r.engine.success(Check::W2), None);
    assert!(r.mismatches.is_empty());
    assert_eq!(r.engine.success(Check::W1), Some(T0 + 1000));
}

#[test]
fn bad_pages_and_rows_fail_the_round() {
    let mut r = rig("w2-paging");
    let rows = |n: usize| -> Vec<Value> {
        (0..n)
            .map(|i| pos(&format!("S{i}USDT"), "Buy", "1", None))
            .collect()
    };
    // A full page without a cursor; the cursor just sent; a side that is
    // not Buy, Sell or ""; a size that is not a decimal; no symbol.
    r.venue.pos_script.push_back(page(rows(200), ""));
    r.venue
        .pos_script
        .extend([page(rows(1), "c1"), page(vec![], "c1")]);
    r.venue
        .pos_script
        .push_back(page(vec![pos("BTCUSDT", "Long", "1", None)], ""));
    r.venue
        .pos_script
        .push_back(page(vec![pos("BTCUSDT", "Buy", "1e3", None)], ""));
    r.venue
        .pos_script
        .push_back(page(vec![json!({"side": "Buy", "size": "1"})], ""));
    // A size with an empty side or without a side, and a negative size,
    // as the OMS refuses them (`query.rs` `signed_size`).
    r.venue
        .pos_script
        .push_back(page(vec![pos("BTCUSDT", "", "1", None)], ""));
    r.venue
        .pos_script
        .push_back(page(vec![json!({"symbol": "BTCUSDT", "size": "2"})], ""));
    r.venue
        .pos_script
        .push_back(page(vec![pos("BTCUSDT", "Buy", "-1", None)], ""));
    for k in 0..8 {
        r.at(T0 + k * 1000);
    }
    assert_eq!(unreadable(&r), Some(8.0));
    for why in [
        "a full page without nextPageCursor",
        "nextPageCursor is the cursor just sent",
        "side \"Long\"",
        "size \"1e3\"",
        "a row without symbol",
        "size \"1\" without a side",
        "size \"2\" without a side",
        "size \"-1\" is negative",
    ] {
        assert_eq!(r.lines_with(why), 1, "{why}");
    }
    // 6 pages: the 5th still has a cursor.
    let before = r.venue.requests.iter().filter(|q| q.0 == PATH).count();
    for i in 0..6 {
        r.venue.pos_script.push_back(page(vec![], &format!("k{i}")));
    }
    r.at(T0 + 8000);
    let after = r.venue.requests.iter().filter(|q| q.0 == PATH).count();
    assert_eq!(after - before, 5);
    assert_eq!(
        r.lines_with("round failed: /v5/position/list: more than 1000 positions"),
        1
    );
    assert_eq!(r.engine.success(Check::W2), None);
    // A venue error fails the round, as for W1.
    r.venue.pos_script.clear();
    r.venue
        .pos_script
        .push_back(Err(RestError::NoAnswer("timeout".into())));
    r.at(T0 + 9000);
    assert_eq!(r.engine.success(Check::W2), None);
    // An empty side with size 0 is no position; an empty page with a
    // cursor is followed; a short page without one ends the read.
    r.venue.pos_script.extend([
        page(vec![pos("BTCUSDT", "", "0", None)], "c2"),
        page(vec![], "c3"),
        page(vec![], ""),
    ]);
    r.at(T0 + 10_000);
    assert_eq!(r.engine.success(Check::W2), Some(T0 + 10_000));
    assert_eq!(r.gauge("watcher_differences", "W2"), Some(0.0));
}

#[test]
fn a_round_that_failed_between_pages_leaves_no_observation() {
    let mut r = rig("w2-failed-between-pages");
    r.write(T0 - 60_000, &[adj("BTCUSDT", "1")]);
    let btc = pos("BTCUSDT", "Buy", "1", Some(T0 - 60_000));
    r.venue.positions = vec![btc.clone(), pos("ETHUSDT", "Buy", "1", None)];
    // The first round reads page 1 (BTCUSDT, with a cursor) and loses
    // page 2 (ETHUSDT): not a complete read, nothing is observed.
    r.venue.pos_script.extend([
        page(vec![btc], "c1"),
        Err(RestError::NoAnswer("timeout".into())),
    ]);
    r.at(T0);
    assert_eq!(r.engine.success(Check::W2), None);
    // The second round is the first complete read: ETHUSDT is the state
    // found at start (no seen time), pending, not deferred.
    r.at(T0 + 1000);
    assert_eq!(r.engine.success(Check::W2), Some(T0 + 1000));
    r.at(T0 + 2000);
    let want = detail("ETHUSDT", "1", "0", "change time unknown");
    assert_eq!(w2_mismatches(&r), vec![(T0 + 2000, want)]);
}

#[test]
fn a_difference_too_large_to_subtract_is_still_a_difference() {
    let mut r = rig("w2-overflow");
    // venue − journal leaves the decimal's range (i128 at 10^8).
    let big = "1701411834604692317316873037158";
    r.write(T0 - 60_000, &[adj("BTCUSDT", "-1")]);
    r.venue.positions = vec![pos("BTCUSDT", "Buy", big, Some(T0 - 60_000))];
    r.at(T0);
    assert_eq!(r.gauge("watcher_differences", "W2"), Some(1.0));
    r.at(T0 + 1000);
    let want = detail("BTCUSDT", big, "-1", "journal entry 61.0 s old");
    assert_eq!(w2_mismatches(&r), vec![(T0 + 1000, want)]);
}

#[test]
fn a_young_journal_change_defers_even_at_the_first_sighting() {
    let mut r = rig("w2-young-first");
    // The venue's time is old, the journal's is 0.5 s old.
    r.write(T0 - 500, &[adj("BTCUSDT", "1")]);
    r.venue.positions = vec![pos("BTCUSDT", "Buy", "2", Some(T0 - 60_000))];
    r.at(T0);
    assert_eq!(r.engine.success(Check::W2), None);
    assert_eq!(r.gauge("watcher_differences", "W2"), Some(1.0));
    r.at(T0 + 1000);
    assert_eq!(r.engine.success(Check::W2), None);
    assert!(w2_mismatches(&r).is_empty());
    r.at(T0 + 2000);
    let want = detail("BTCUSDT", "2", "1", "journal entry 2.5 s old");
    assert_eq!(w2_mismatches(&r), vec![(T0 + 2000, want)]);
    assert_eq!(r.engine.success(Check::W2), Some(T0 + 2000));
    // A known time exactly 2 s old is old: a first sighting is pending.
    r.write(T0 + 1000, &[adj("ETHUSDT", "1")]);
    r.at(T0 + 3000);
    assert_eq!(r.engine.success(Check::W2), Some(T0 + 3000));
    assert_eq!(r.gauge("watcher_differences", "W2"), Some(1.0));
    // 1 µs short of 2 s is young (µs rounded up to ms, never older).
    r.journal
        .append((T0 + 2000) * 1000 + 1, &[adj("SOLUSDT", "1")]);
    r.at(T0 + 4000);
    assert_eq!(r.engine.success(Check::W2), Some(T0 + 3000));
}

#[test]
fn a_deferred_round_is_not_a_success() {
    let mut r = rig("w2-deferred");
    r.at(T0);
    assert_eq!(r.engine.success(Check::W2), Some(T0));
    // The venue moves 100 ms before every round and the journal never
    // follows: every round is deferred, none confirms.
    for k in 1..=5 {
        let size = k.to_string();
        let t = T0 + k * 1000;
        r.venue.positions = vec![pos("BTCUSDT", "Buy", &size, Some(t - 100))];
        r.at(t);
        assert_eq!(r.engine.success(Check::W2), Some(T0), "round {k}");
    }
    assert!(r.mismatches.is_empty());
    assert_eq!(r.gauge("watcher_check_age_s", "W2"), Some(5.0));
    assert_eq!(r.gauge("watcher_differences", "W2"), Some(1.0));
    // The heartbeat carries W2's last success, not the deferred rounds.
    let (at, checks) = r.heartbeats.last().unwrap();
    assert_eq!(*at, T0 + 5000);
    assert!(checks.contains(&(Check::W2, Some(T0))));
    assert!(checks.contains(&(Check::W1, Some(T0 + 4000))));
}

#[test]
fn sizes_found_at_the_first_round_have_no_seen_time() {
    let mut r = rig("w2-first-sizes");
    r.venue.positions = vec![pos("BTCUSDT", "Buy", "1", None)];
    // The first rounds fail before they read every page (no answer, an
    // unreadable page without BTCUSDT): the third one is the first read,
    // and its sizes are the state found at start.
    r.venue.pos_script.extend([
        Err(RestError::NoAnswer("timeout".into())),
        page(vec![json!({"side": "Buy", "size": "1"})], ""),
    ]);
    r.at(T0);
    r.at(T0 + 1000);
    r.at(T0 + 2000);
    assert_eq!(r.engine.success(Check::W2), Some(T0 + 2000));
    r.at(T0 + 3000);
    let want = detail("BTCUSDT", "1", "0", "change time unknown");
    assert_eq!(w2_mismatches(&r), vec![(T0 + 3000, want)]);
    // A size that appears later was seen to change: its time is the round
    // that first saw it, and it defers for 2 s.
    r.venue.positions.push(pos("ETHUSDT", "Buy", "1", None));
    r.at(T0 + 4000);
    r.at(T0 + 5000);
    assert_eq!(r.engine.success(Check::W2), Some(T0 + 3000));
    r.at(T0 + 6000);
    let want = detail("ETHUSDT", "1", "0", "journal entry 2.0 s old");
    // Confirmed at T0 + 6 s; its send waits for the hold (U19a7).
    assert_eq!(r.confirmed[1..], [(T0 + 6000, want)]);
    assert_eq!(r.engine.success(Check::W2), Some(T0 + 6000));
}

#[test]
fn a_closed_venue_position_defers_until_2_s_after_it_was_first_seen_flat() {
    let mut r = rig("w2-closed");
    r.write(T0 - 60_000, &[adj("BTCUSDT", "1"), adj("ETHUSDT", "1")]);
    r.venue.positions = vec![
        pos("BTCUSDT", "Buy", "1", Some(T0 - 60_000)),
        pos("ETHUSDT", "Buy", "1", Some(T0 - 60_000)),
    ];
    r.at(T0);
    assert_eq!(r.engine.success(Check::W2), Some(T0));
    // Both close at the venue at T0 + 0.5 s: no row, no updatedTime. The
    // journal books ETHUSDT's close at T0 + 1.5 s and never BTCUSDT's.
    r.venue.positions.clear();
    r.at(T0 + 1000);
    r.write(T0 + 1500, &[adj("ETHUSDT", "-1")]);
    r.at(T0 + 2000);
    assert_eq!(r.engine.success(Check::W2), Some(T0));
    assert!(r.mismatches.is_empty());
    r.at(T0 + 3000);
    let want = detail("BTCUSDT", "0", "1", "journal entry 2.0 s old");
    assert_eq!(w2_mismatches(&r), vec![(T0 + 3000, want)]);
    assert_eq!(r.gauge("watcher_mismatches_total", "W2"), Some(1.0));
    assert_eq!(r.engine.success(Check::W2), Some(T0 + 3000));
}

#[test]
fn a_difference_that_changes_every_round_without_a_venue_time_is_not_a_success() {
    let mut r = rig("w2-changes-no-time");
    r.venue.positions = vec![pos("BTCUSDT", "Buy", "1", None)];
    r.at(T0);
    assert_eq!(r.engine.success(Check::W2), Some(T0));
    // A new size at every round, without updatedTime: each is young.
    for k in 1..=6 {
        let size = (k + 1).to_string();
        r.venue.positions = vec![pos("BTCUSDT", "Buy", &size, None)];
        r.at(T0 + k * 1000);
    }
    assert_eq!(r.engine.success(Check::W2), Some(T0));
    assert!(r.mismatches.is_empty());
    assert_eq!(r.gauge("watcher_check_age_s", "W2"), Some(6.0));
}

#[test]
fn a_size_seen_by_a_round_that_then_fails_keeps_its_seen_time() {
    let mut r = rig("w2-seen-then-fails");
    r.at(T0);
    assert_eq!(r.engine.success(Check::W2), Some(T0));
    // The venue opens a position the journal never books, while the OMS
    // does not answer: the rounds read every page and then fail.
    r.venue.positions = vec![pos("BTCUSDT", "Buy", "1", None)];
    r.status_down = Some("connection refused".into());
    for k in 1..=3 {
        r.at(T0 + k * 1000);
    }
    assert_eq!(r.engine.success(Check::W2), Some(T0));
    r.status_down = None;
    // The size was first seen at T0 + 1 s: 3 s old at the first round the
    // OMS answers, so that round is pending, not deferred.
    r.at(T0 + 4000);
    assert_eq!(r.engine.success(Check::W2), Some(T0 + 4000));
    r.at(T0 + 5000);
    let want = detail("BTCUSDT", "1", "0", "journal entry 4.0 s old");
    assert_eq!(w2_mismatches(&r), vec![(T0 + 5000, want)]);
}

#[test]
fn five_fills_per_second_for_60_s_give_no_mismatch() {
    let mut r = rig("w2-fills");
    let size = fills(&mut r, 0, (T0, T0 + 60_000), T0, T0 + 60_000);
    assert_eq!(size, 300);
    assert!(r.mismatches.is_empty(), "{:?}", r.mismatches);
    // Every round in the fills was deferred: W2's age rose for 60 s.
    assert_eq!(r.engine.success(Check::W2), Some(T0));
    assert_eq!(r.gauge("watcher_check_age_s", "W2"), Some(60.0));
    assert_eq!(r.gauge("watcher_mismatches_total", "W2"), None);
    // The journal catches up 300 ms after the last fill: W2 agrees again.
    fills(&mut r, size, (T0, T0 + 60_000), T0 + 60_100, T0 + 61_000);
    assert_eq!(r.engine.success(Check::W2), Some(T0 + 61_000));
    assert_eq!(r.engine.state().position("BTCUSDT").to_string(), "300");
    assert!(r.mismatches.is_empty());
}

#[test]
fn a_difference_planted_after_the_fills_stop_is_confirmed_within_3_s() {
    let mut r = rig("w2-plant");
    let mut size = fills(&mut r, 0, (T0, T0 + 10_000), T0, T0 + 12_000);
    assert!(r.mismatches.is_empty());
    let mut t = T0 + 12_000;
    // Plants at every phase of the 1 s round in steps of 100 ms, before
    // the round's read; then one 1 ms after a round's read.
    let phases: Vec<(u64, bool)> = (0..10)
        .map(|p| (p * 100, false))
        .chain([(0, true)])
        .collect();
    for (phase, after_read) in phases {
        let at = t + 1000 - t % 1000 + phase;
        for _ in 0..20 {
            t += 100;
            if t == at {
                break;
            }
            r.at(t);
        }
        assert_eq!(t, at);
        if after_read {
            r.at(t);
        }
        let plant = at + u64::from(after_read);
        size += 1;
        r.venue.positions = vec![pos("BTCUSDT", "Buy", &size.to_string(), Some(plant))];
        if !after_read {
            r.at(t);
        }
        // The confirmation, not the send: after the first, the sends wait
        // for the hold it set (U19a7).
        let before = r.confirmed.len();
        for _ in 0..40 {
            if r.confirmed.len() > before {
                break;
            }
            t += 100;
            r.at(t);
        }
        let got = &r.confirmed;
        assert_eq!(got.len(), before + 1, "phase {phase} {after_read}");
        let late = got[before].0 - plant;
        assert!((2000..=3000).contains(&late), "phase {phase}: {late} ms");
        // At a round start +2,000 ms; just after a round's read just
        // under +3,000 ms.
        assert_eq!(
            late,
            if after_read {
                2999
            } else {
                2000 + (1000 - phase) % 1000
            }
        );
        // The journal follows; the difference ends.
        r.write(t, &[adj("BTCUSDT", "1")]);
        for _ in 0..30 {
            t += 100;
            r.at(t);
        }
        assert_eq!(r.gauge("watcher_differences", "W2"), Some(0.0));
    }
    // The first was sent and paid; the 10 confirmed under its hold are one
    // identity (d = 1 each time), owed until a clear (U19a7).
    assert_eq!(r.gauge("watcher_mismatch_active", "W2"), Some(1.0));
    assert_eq!(w2_mismatches(&r).len(), 1);
    assert_eq!(r.gauge("watcher_mismatches_total", "W2"), Some(11.0));
    assert!(r.mismatches.iter().all(|m| m.1 == Check::W2));
}

#[test]
fn a_missing_updated_time_falls_back_to_w4s_last_exec_time() {
    // W2 every 1 s and W4 every 5 s on one rig: W2 reads W4's newest
    // agreeing execTime per symbol.
    let mut r = Rig::new("w2-w4-time");
    let w4 = W4::new(&config().rules, r.log.clone());
    let w2 = W2::with_exec_times(w4.exec_times());
    r.engine.add_check(Box::new(w2), 1000);
    r.engine.add_check(Box::new(w4), 5000);
    // BTCUSDT and ETHUSDT: the journal booked one fill each 60 s ago, which
    // the venue lists with an execTime 100 ms before T0 (the record time
    // and the venue's execTime come from two clocks). The venue holds 2:
    // BTCUSDT without updatedTime (its size found at the first round, so
    // no seen time either), ETHUSDT with an updatedTime 60 s old. SOLUSDT:
    // a venue position without updatedTime and without a W4 time.
    r.write(
        T0 - 60_000,
        &[
            ext("BTCUSDT:x", "BTCUSDT", "1", (T0 - 100) * 1000),
            ext("ETHUSDT:y", "ETHUSDT", "1", (T0 - 100) * 1000),
        ],
    );
    r.venue.executions = vec![
        exec("BTCUSDT", "x", "Trade", "Buy", "1", T0 - 100),
        exec("ETHUSDT", "y", "Trade", "Buy", "1", T0 - 100),
    ];
    r.venue.positions = vec![
        pos("BTCUSDT", "Buy", "2", None),
        pos("ETHUSDT", "Buy", "2", Some(T0 - 60_000)),
        pos("SOLUSDT", "Buy", "1", None),
    ];
    // At T0 W2 compares before W4's first sweep: no W4 time yet. Every
    // difference is a first sighting.
    r.at(T0);
    assert_eq!(r.engine.success(Check::W2), Some(T0));
    assert_eq!(r.gauge("watcher_differences", "W2"), Some(3.0));
    // At +1 s the W4 time (1.1 s old) is younger than 2 s: BTCUSDT (no
    // updatedTime) and ETHUSDT (an older updatedTime) are deferred; the
    // round is no success. SOLUSDT has no time at all: old, confirmed.
    r.at(T0 + 1000);
    let sol = detail("SOLUSDT", "1", "0", "change time unknown");
    assert_eq!(r.confirmed, vec![(T0 + 1000, sol.clone())]);
    assert_eq!(r.engine.success(Check::W2), Some(T0));
    // At +2 s the W4 time is 2.1 s old: both are confirmed.
    r.at(T0 + 2000);
    let age = "journal entry 2.1 s old";
    assert_eq!(
        r.confirmed,
        vec![
            (T0 + 1000, sol),
            (T0 + 2000, detail("BTCUSDT", "2", "1", age)),
            (T0 + 2000, detail("ETHUSDT", "2", "1", age)),
        ]
    );
    assert_eq!(r.engine.success(Check::W2), Some(T0 + 2000));
}

#[test]
fn the_venue_size_of_every_symbol_is_a_gauge() {
    let mut r = rig("w2-position-gauge");
    let size = |r: &Rig, symbol: &str| {
        r.metrics
            .get("watcher_position_qty", &[("symbol", symbol)])
    };
    r.venue.positions = vec![
        pos("BTCUSDT", "Buy", "0.25", None),
        pos("ETHUSDT", "Sell", "3", None),
    ];
    // The sizes are the venue's: they do not wait for the OMS.
    r.status_down = Some("connection refused".into());
    r.at(T0);
    assert_eq!(size(&r, "BTCUSDT"), Some(0.25));
    assert_eq!(size(&r, "ETHUSDT"), Some(-3.0));
    // A position that went flat has no row at the venue: it is 0.
    r.venue.positions = vec![pos("BTCUSDT", "Buy", "0.5", None)];
    r.at(T0 + 1000);
    assert_eq!(size(&r, "BTCUSDT"), Some(0.5));
    assert_eq!(size(&r, "ETHUSDT"), Some(0.0));
    // One failed read keeps the last size; 10 s without a complete read
    // removes it, also while a kill pauses the engine and only the ages are
    // exported.
    for k in 0..30 {
        let no = RestError::NoAnswer("timeout".into());
        r.venue.pos_script.push_back(Err(no));
        r.at(T0 + 2000 + k * 1000);
        let want = (k < 10).then_some(0.5);
        assert_eq!(size(&r, "BTCUSDT"), want, "read {k}");
    }
    assert_eq!(size(&r, "ETHUSDT"), None);
    r.venue.pos_script.clear();
    r.at(T0 + 40_000);
    assert_eq!(size(&r, "BTCUSDT"), Some(0.5));
    r.engine.export_ages(T0 + 50_000);
    assert_eq!(size(&r, "BTCUSDT"), Some(0.5));
    r.engine.export_ages(T0 + 50_001);
    assert_eq!(size(&r, "BTCUSDT"), None);
}

#[test]
fn a_journal_position_the_venue_never_listed_has_a_size_of_0() {
    let mut r = rig("w2-gauge-journal-only");
    r.write(T0 - 60_000, &[adj("BTCUSDT", "1")]);
    let l = [("symbol", "BTCUSDT")];
    r.at(T0);
    r.at(T0 + 1000);
    assert_eq!(r.metrics.get("watcher_position_qty", &l), Some(0.0));
}

#[test]
fn a_size_outlives_three_intervals_and_no_step_back_of_the_clock() {
    let mut r = Rig::new("w2-gauge-age");
    r.engine.add_check(Box::new(W2::default()), 5000);
    r.venue.positions = vec![pos("BTCUSDT", "Buy", "1", None)];
    let l = [("symbol", "BTCUSDT")];
    r.at(T0);
    r.engine.export_ages(T0 + 15_000);
    assert_eq!(r.metrics.get("watcher_position_qty", &l), Some(1.0));
    r.engine.export_ages(T0 - 60_000);
    assert_eq!(r.metrics.get("watcher_position_qty", &l), None);
}
