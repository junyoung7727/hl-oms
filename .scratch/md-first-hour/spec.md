# The hour before the first sealed hour blocks L1 and fakes a seal lag

Status: ready-for-agent

Found in the 24 h user-level pilot on the Linux PC (owner junyoung, 2026-11-29 ~ 12-01; binaries built from main `654a2b8`; Bybit BTCUSDT+ETHUSDT).

## What happened

The collector started at 2026-11-29 02:22:51 UTC, not on the hour. The seal ran with `--first-hour 2026-11-29T03`, so by design (F7) the partial hour `date=2026-11-29/hour=02` is never sealed: its two `.partial` files stay in `crypto/l0/_open/`. The day seal of 11-29 skips them (`dayseal.rs`, "an hour before first_hour is never sealed") and wrote the 11-29 and 11-30 manifests.

Two readers do not know about `first_hour`:

1. **md-archiver** (`crates/md-archiver/src/input.rs` `date_state`): any file under `_open/venue=V/date=D` makes the date `NotSealed`. So 11-29 waits forever, and 11-30 waits on "the date before, 2026-11-29, is not day-sealed" (`build.rs`). Every later date chains on the one before, so L1 is never built for any date. Real run, 2026-12-01 12:06 UTC: `{"built":0,"waiting":3}`.
2. **`lake_seal_lag_hours`** (`md_lake::seal::unsealed_hours`, called from `md-collector/src/obs.rs` `seal_lag_loop`): the same open hour counts as unsealed, so the metric reported ~58 h and the `LakeSealLag` alert fires for 7 days (the lookback), while every real hour was sealed.

The same happens on any install whose first start is not on the hour (the X1 install included).

## Required behaviour

- An hour before the seal's first hour never blocks L1 of its date or of any later date, once the day seal of that date is done.
- `lake_seal_lag_hours` does not count an hour before the seal's first hour.
- No L0 byte is deleted. The pre-first-hour files keep existing (moving them is allowed only if every reader and the lake audit still find them, and the design says so).
- A date whose real hours are not all sealed still waits, exactly as now.
- The readers must not need a CLI flag that can disagree with the seal's own `--first-hour`. The source of truth is what the seal wrote in the lake (for example the day-seal record or manifest), not a second configuration value. Pick the mechanism; record it as an ADR if it changes a persisted shape or the lake contract.

## Open owner decision (default used)

Whether the partial first hour should instead be sealed (keeps ~37 min of data in sealed L0). Default: keep F7 (not sealed) and only fix the readers; say in the PR how a later change could seal it.

## Mechanism (chosen in implementation, ADR-041)

- The first hour is the earliest hour of the venue with a seal log (`md_lake::seal::first_logged_hour`). The seal writes a log for every closed hour from its first hour on, in order, without skipping one, and none before it. No persisted shape and no lake contract change.
- `md-archiver` `date_state`: an open file in a `hour=HH` folder before that hour is not part of the date. A date with only such files is "no L0". A file in a folder not named `hour=HH` (00–23) still makes the date wait.
- `unsealed_hours` (`lake_seal_lag_hours`): an hour before that hour is left out.
- No seal log yet (fresh install, the seal never ran): no first hour is known, and every open file counts as before (the archiver waits, the lag counts). A seal that never runs is a lag.

## Tickets

- `issues/01-archiver-first-hour.md`
- `issues/02-seal-lag-first-hour.md`
