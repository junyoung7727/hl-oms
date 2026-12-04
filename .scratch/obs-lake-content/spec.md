# Lake content per date: L1 freshness, rows, duplicates, parse errors, distribution, and the daily goal alert

Status: ready-for-agent

## Owner instruction and context (shared by branches a, b, c)

Owner (junyoung), DM 2026-12-05 00:24 KST: "빈곳 다 채워주셈" — fill every gap of the 3-layer review of the installed dashboards (DM event c97674da, 2026-12-05 00:18 KST). The review frame (system = SRE golden signals; flow = freshness, volume, job success, job duration; content = correctness, gaps, duplicates, schema change, value distribution; lineage links the layers) and its gaps, measured on the owner's Linux PC against the installed D2/D3/D5 and rules:

| Layer | Gap | Branch |
|---|---|---|
| system | memory of the daily jobs (archiver OOM-killed at MemoryMax=4G on 2026-12-04 10:13 KST, not on any panel); collector and Grafana memory; CPU; host memory and swap (swap was 7/7 GiB used on 2026-12-05 00:3x KST) | a (jobs), c (collector, Grafana, host) |
| system | collector error-log lines: alert MdErrorLogs only, no panel | a |
| system | L0 write errors: alert only, no panel | a |
| flow | daily-job success/failure: DailyJobFailed goes to Alertmanager directly, so it is not in ALERTS and not on any panel | a |
| flow | daily-job duration | a |
| flow | daily volume: `lake_l0_bytes_total` is pushed but on no panel (2026-12-03 L0 was 1.39 GB on disk vs 0.46–0.64 GB the days before) | a |
| flow | day-level freshness: L1 is built only through 2026-12-02 on 2026-12-05 and no panel shows it | b |
| content | files not audited: alert only, no panel (26 on 2026-12-05) | a |
| content | duplicates, schema change, value distribution vs normal, per-date row counts | b |
| lineage | only a text list of the four jobs in D3 | a (D6 flow row), b (per-stage freshness) |
| goal | the top-level objective "yesterday's data (UTC date) is in L1 and audited by 11:30 KST" has no panel and no alert | b |

The three branches are stacked: a on origin/main, b on a, c on b. A new dashboard D6 (created in a) holds the daily pipeline view; D3 keeps system health. Dashboard text follows the plain-Korean style of #81 (title = question; each panel description has **무엇** / **정상** / **이상할 때** and names its alert, or says there is none).


## Why (this branch)

Nothing tells whether yesterday's data reached L1, nor whether a date's content looks like a normal day. md-archiver already knows the facts per date when it commits it (`crates/md-archiver/src/run.rs`: files, `gap_rows_by_kind`, `unattributed_trade_drops`; `build.rs`: trade de-duplication, `parse_error` rows) but only logs them. The qdp audit pushes `lake_audit_*` (contract `contracts/lake/xrepo/metrics.json`), which says whether files are intact, not whether a day looks normal.

## Required behaviour

1. **md-archiver pushes per-date metrics** to VictoriaMetrics `POST /api/v1/import/prometheus` on a new optional flag `--vm 127.0.0.1:<port>` (loopback only). Without the flag nothing is pushed (tests and hand runs keep working). After each date is committed, push with **sample timestamp = the end of that UTC date (`date + 1 day − 1 ms`)** and no `date` label, so each series is one line over days and can be compared with earlier days by `offset`/`*_over_time`. Labels `venue` plus what is listed:
   - `lake_l1_rows{table}` rows written per L1 table.
   - `lake_l1_gap_rows{kind}` = `gap_rows_by_kind` of the date (all kinds, 0 included, so a kind that disappears shows 0). `parse_error` here is the schema-change signal.
   - `lake_l1_dup_rows{table}` rows dropped by de-duplication (count them where the build drops them; 0 for tables without de-duplication).
   - `lake_l1_unattributed_trade_drops`.
   - `lake_l0_date_bytes{channel}` on-disk bytes of the date's L0 files read.
   - `lake_l1_trade_px_range_bp{symbol}` = (max − min) / median trade price × 10 000 over the date, and `lake_l1_trades{symbol}` — per symbol, the only per-symbol series (cardinality: 2 per symbol per venue, 판단(모델 아님) acceptable at 500 symbols).
   - If the build already reconstructs best bid/ask: `lake_l1_crossed_book_rows` (book states with best bid ≥ best ask). If it does not, leave it out and say so; do not add a book model for it.
   And once at the end of the run, with timestamp = now: `lake_l1_built_through_ts` = end of the newest UTC date that has L1 (unix s; pushed even when nothing new was built, so it keeps a fresh sample), and `lake_archiver_waiting_dates` = dates day-sealed but not built.
   A push failure does not undo a commit; after all dates the run exits non-zero with the reason (so DailyJobFailed fires), and a re-run pushes again (same timestamps). Reuse obs-push's line format (`vm_line`) if it fits.
2. **Unit**: `md-archiver@.service` passes `--vm 127.0.0.1:8428`. The archiver unit must be allowed loopback only (add `IPAddressDeny=any` + `IPAddressAllow=localhost` if it has no network rule now; check the units deploy rules).
3. **Daily goal alert** `LakeDailyIncomplete` (P2) in `deploy/observability/vmalert/metrics/lake.rules.json`, per venue of venues.toml: yesterday's UTC date is not in L1 by 03:00 UTC (12:00 KST), i.e. `time() - max by (venue) (last_over_time(lake_l1_built_through_ts{venue="V"}[3d])) > 27 * 3600 or absent_over_time(lake_l1_built_through_ts{venue="V"}[3d])`. The audit half of the goal stays with LakeAuditStale/LakeAuditFailed. vmalert-tool unit tests in `deploy/observability/vmalert/tests/lake.test.json`: does not fire at 02:59 UTC with yesterday missing, fires at 03:01; does not fire when built through yesterday; fires when absent.
4. **D6 content rows** (D6 comes from branch a):
   - **흐름** row gets per-stage freshness stats: collector heartbeat age, `lake_seal_lag_hours`, L1 built through (as a date), time since last audit; and the goal stat "어제 데이터 완료" (green when built through yesterday and audit ran after it).
   - **내용 (날짜별)**: bars per UTC date of `lake_l1_rows` per table with the 7-day median line (`quantile_over_time(0.5, …[7d] offset 1d)`, sampled at 1d step) and the ratio today/median; `lake_l0_date_bytes` per channel; duplicates per table; gap rows per kind with `parse_error` highlighted (description: a sudden parse_error count = the venue changed its message format); per-symbol trade price range as a `topk(20, …)` table of the latest date and its ratio to the symbol's 7-day median.
   - Every description says what is normal and that the 7-day baseline is a judgment, not a rule (판단(모델 아님)), and that no alert is attached except LakeDailyIncomplete.
5. **Live schema hint on D2**: bytes per message per channel (`sum by (venue, market, channel) (rate(md_bytes[5m])) / sum by (…) (rate(md_msgs[5m]))`) with its 7-day median as a recording rule in market-data.rules.json (e.g. `md_bytes_per_msg:median7d`); description: a jump while the message count is steady suggests a format change. No alert.
6. **D5 baseline**: next to "매수·매도 가격 차이가 큰 종목 20개", a `topk(20, …)` table of spread now / the symbol's 1-day median (recording rule over `md_spread_bp`, 판단(모델 아님) window). Must stay a topk table (D2/D5 scale rule, ADR-044).
7. **Catalogue, checks, tests**: metrics.toml rows for every new metric and record; G-rules cover the new panels; units check pins `--vm` on the archiver. Archiver tests (loopback fake VM): pushed names, labels, timestamps (end of date), values against a small built fixture; no push without `--vm`; push failure → commit kept, exit non-zero; re-run pushes the same samples. Red first.
8. **Docs**: §12.x D6 updated, md-archiver operations doc (`docs/operations/md-archiver.md`) on the metrics and `--vm`, ADR (next free number) for "archiver pushes per-date content metrics; daily goal alert", registry, docs/generated.

## Not in scope

Changing what the archiver builds or its memory use (the 4 GiB OOM fix is separate). Changes to the qdp auditor (other repo).
