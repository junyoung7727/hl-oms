# md-archiver writes each hour of a book topic when the hour is complete, so its memory no longer grows with the whole day

Status: ready-for-agent

## Owner instruction and context

Owner (junyoung), DM 2026-12-05 15:42 KST: "ㄱㄱ" to the proposal (DM event 3a1be74a): (가) raise the live md-archiver MemoryMax 4G → 8G now as a live-only systemd drop-in (not in this repo), (나) this branch: change md-archiver so a book topic's rows are written per hour as soon as the hour can no longer change ("streaming"), then lower the live cap back to 4G.

Measured on the owner's Linux PC (systemd, cgroup v2), hl-oms main 88f0471:
- `md-archiver@bybit` (`--threads 1`, `MemoryMax=4G`) was OOM-killed on 2026-12-04 10:13 KST and again on 2026-12-05 10:13 KST (Mem peak 4G, swap 775.5M, CPU 2 min 59 s), both times on the date 2026-12-03. L1 is built only through 2026-12-02.
- L0 bytes per UTC date (all files below `l0/venue=bybit`, excluding `_*` dirs): 2026-12-02 0.60 GB, 2026-12-03 1.39 GB, 2026-12-04 1.41 GB. BTCUSDT `orderbook.50` alone: 200 MB, 392 MB, 392 MB.
- docs/operations/md-archiver.md §5: synthetic 3.2 M book rows, `--threads 1` → peak RSS 2.57 GB (≈800 B per row). The pilot copy dry run peaked at 2.9 GB on 0.6 GB days.

Why memory grows with the day (crates/md-archiver/src/build.rs at 88f0471): `replay_topic` replays all L0 files of one topic and returns a `TopicOut` whose `book: BTreeMap<usize, Vec<BookRow>>` holds every book row of the whole date (24 hour buckets). Only after the replay ends does `write_topic` sort each hour bucket and push it to the open hour file (`Out::push` → `FileWriter`, which already closes a row group every ~16 MiB). Peak memory is therefore (rows of the largest topic's date) × ~800 B × `--threads`. A busier market day makes it larger without bound; a fixed cap will fail again.

## Required behaviour

1. **Bounded memory for book topics.** While replaying a book topic, push the rows of hour bucket h to the output as soon as no later input record of this topic can add a row to bucket h, and free them. The peak memory of one book topic is then bounded by the rows of a small window of hours (target: at most 2 hour buckets in memory at once, plus the open writers' row-group buffers), not by the whole date.
   - Find the real "hour h is complete" condition from the code: the order in which `replay_topic` receives files (`tfiles`: D−1 and D files of the topic, in `files` order) and records, `BookReplay::bucket` / `hour_of(recv_ns)`, hourly checkpoint rows (`hours`, `next_hour`, `advance`), connection handovers (`followed`, `seq`), note ends (`ends`) and session/open files that span hours. Write the condition down in the code comment and in the ADR.
   - If for some input shape no safe watermark exists (a later record could still land in an earlier bucket), keep that bucket until it is safe or until the end of the replay. Correctness wins over memory: never write a bucket early if a row could still join it.
   - Small channels (`settings.small_channels`, one `day.parquet`) keep today's behaviour unless the same rule applies trivially.
2. **Byte-identical output.** For every input, every L1 file (book_msg, trade, ticker, instrument, gap) and every manifest/commit record must be byte-for-byte the same as the code at origin/main produces, for any `--threads`. Rows inside each output file must keep their order (sort key per symbol; topics in the same order) so row groups and footers stay identical. Existing tests (including `threads_do_not_change_the_bytes`) must pass unchanged.
3. **Trades and tickers.** Measure (synthetic or real) how much of the peak the trade and ticker rows take. If they are a significant share (판단(모델 아님): more than 20 % of the peak on the 2026-12-03 real-data run), apply the same per-hour push where it is safe (trade de-duplication over D−1 and D must stay exact; `facts.trade_px` may keep its per-row price, 8 B per row). Otherwise leave them and record the measurement.
4. **Failure semantics unchanged.** Rows pushed early go to the same `.tmp` files as today; the date is committed only at the end exactly as today. A failure or kill in the middle of a date leaves no committed L1 for that date and the next run rebuilds it, as today. The #84 per-date metrics push (ADR-046) is unchanged.
5. **Tests.**
   - A new test whose topic has records spanning several hours, a connection handover across an hour boundary, a note end, a gap and a record whose `recv_ns` is in hour h but which sits in a file read after files of hour h+1 (if the L0 layout allows it; if not, explain why it cannot happen). It must produce byte-identical files to the old path. Keep the old path reachable only inside the test build if you need it as the oracle, or compare against golden bytes generated at origin/main and committed as test data — choose the smaller one and say why.
   - Update `tests/memory.rs` (manual, `--ignored`): add a mode that asserts peak RSS of a 24-hour synthetic book day is at most ~1/6 of the whole-day path (판단(모델 아님)) and print both numbers. Run it by hand in release mode and record the numbers in the PR and in docs/operations/md-archiver.md §5.
6. **Real-data check (read-only, by hand, recorded in the report).**
   - Do NOT touch the live lake except to read it. Copy the L0 needed for UTC date 2026-12-03 (its files and the 2026-12-02 files the build reads, plus `_seal`/`_manifest`/`_session` entries the build needs) from `/mnt/nvme/lake/crypto` into a lake under your tmp dir.
   - Wait until `systemctl is-active md-archiver@bybit.service` is not `active` / `activating` before any real-data run (the owner's catch-up run may be using up to 8 GB; the PC has 30 GB RAM and a full swap). Poll at most every 60 s, at most 6 h; if still active after that, skip the real-data run and say so.
   - Run the new binary on the copy under `systemd-run --user --scope -p MemoryMax=4G -p MemorySwapMax=0` with `--threads 1`, record peak memory (`/usr/bin/time -v` max RSS or the scope's `memory.peak`) and wall time.
   - Reference bytes: if the live lake by then has L1 for 2026-12-03 (built by the old code under the owner's 8G drop-in), compare every data file of that date byte-for-byte (sha256) with your build. If it does not, build the reference yourself with the origin/main binary under `MemoryMax=9G` only if `MemAvailable` is above 12 GB at that moment; otherwise skip the comparison and say so. Report any difference (file, first differing row) — a difference is a MUST fix, not a note.
7. **Docs.** docs/operations/md-archiver.md: memory model (§5) rewritten with the new numbers (synthetic and real), what still scales with the day (if anything), and the unit's `MemoryMax`. Keep `MemoryMax=4G` in deploy/observability/systemd/md-archiver@.service unless the measurements say 4G is too small for a 2026-12-03-sized day; then raise it to the measured peak × 1.5 rounded up and say so. Add a line: "The live PC has a temporary drop-in `/etc/systemd/system/md-archiver@bybit.service.d/memory-8g.conf` (2026-12-05); remove it after installing this change (`systemctl daemon-reload`)." New ADR (next free number) for the streaming rule and its completeness condition.

## Out of scope
- Any change to L1 schema, file layout, sort order, commit protocol, the collector, seal, audit, vmalert rules or dashboards.
- Installing anything on the PC.
