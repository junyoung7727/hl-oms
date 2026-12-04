# Daily jobs on the dashboards: result, duration, memory, CPU, daily volume (D6)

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

The four daily jobs (`md-lake-seal@`, `md-archiver@`, `crypto-lake-audit@`, `oms-export`) report only through `DailyJobFailed` (ADR-043): one Telegram line, nothing on a dashboard, no duration, no memory. On 2026-12-04 the archiver died at its 4 GiB cap and no panel showed how close the earlier runs had come (2.9 GB peak on 2026-11-30, measured by hand). systemd keeps the numbers after the job ends: on this PC `systemctl show md-archiver@bybit -p MemoryPeak -p MemoryMax` printed `MemoryPeak=4294967296` and `MemoryMax=4294967296` 14 hours after the OOM kill (2026-12-05 00:3x KST, systemd on Ubuntu, cgroup v2).

## Required behaviour

1. **daily-job-alert pushes job metrics.** Both modes (`fire` from `OnFailure=`, `resolve` from `OnSuccess=`) read `systemctl show -p Result -p ExecMainStatus -p ExecMainStartTimestampMonotonic -p ExecMainExitTimestampMonotonic -p MemoryPeak -p MemoryMax -p CPUUsageNSec <unit>` (resolve did not read it before) and push gauges to VictoriaMetrics `POST /api/v1/import/prometheus` on a new required flag `--vm 127.0.0.1:<port>` (loopback only, same address rule as `--alertmanager`). Labels: `job` = the template name (`md-lake-seal`, `md-archiver`, `crypto-lake-audit`, `oms-export`), `venue` (absent for oms-export). Gauges:
   - `daily_job_last_end_ts` (unix s, wall clock given to `run`), `daily_job_last_ok` (1 on resolve, 0 on fire), `daily_job_last_success_ts` (resolve only).
   - `daily_job_duration_seconds` = exit − start monotonic (omit when either is 0 or missing).
   - `daily_job_memory_peak_bytes`, `daily_job_memory_max_bytes`, `daily_job_cpu_seconds` — each omitted when systemd prints `[not set]`, `infinity`, an empty value or a value that does not parse.
   The alert post comes first and keeps its current behaviour and exit codes. The metric push uses the same retry shape (`Retry::DEFAULT`); if it fails after the alert was posted, print why and exit 1 (the handler unit then shows in `systemctl list-units --failed`). A refused unit name still posts nothing anywhere.
2. **Units.** `daily-job-alert@.service` and `daily-job-resolve@.service` pass `--vm 127.0.0.1:8428`; the sandbox lines stay (IPAddressAllow=localhost already covers it). Measure the handler's peak memory in a test run if MemoryMax=32M could be at risk, else keep it.
3. **Collector error-log count as a metric.** A vlogs recording rule in `deploy/observability/vmalert/logs/` (vmalert-logs already remote-writes to VictoriaMetrics) recording the error lines of md-collector per venue over 5 minutes, e.g. `md_collector_error_lines_5m{venue}`. Check vmalert's vlogs recording-rule syntax at the pinned version; if it cannot record, say so and leave the panel out.
4. **New dashboard D6** `deploy/observability/grafana/dashboards/d6-pipeline.json`, uid `d6-pipeline`, title `D6 하루 데이터 파이프라인: 어제 데이터가 다 저장되고 검증됐나`. Rows:
   - **흐름 (계보)**: a text panel drawing the chain collector → L0 hour files → hour seal (:05) → day seal → archiver L1 (10:10 KST) → audit (11:30 KST), each step with its unit, its output path under `/mnt/nvme/lake/crypto/`, and which panel shows it.
   - **하루 작업**: a table, one row per job and venue: last result (성공/실패 with colour), time since last success, duration, peak memory, cap, peak/cap %, CPU seconds. A time series of peak/cap per job (threshold line at 80 %, 판단(모델 아님)). A time series of duration per job.
   - **하루치 양**: daily raw volume `increase(lake_l0_bytes_total[1d])` drawn as one bar per UTC day (say in the description it is payload bytes before zstd, not disk bytes, and that a collector restart is handled by `increase`).
   - **감사**: files not yet audited (`lake_audit_not_audited_files`, alert LakeNotAudited) and L0 write errors (`lake_l0_write_errors_total`, alert LakeL0WriteError).
   Variables: `거래소` as in D2.
5. **D3**: add the collector error-line panel (item 3) and replace the text in "매일 도는 작업이 실패했을 때" with a pointer to D6 (keep the `systemctl list-units --failed …` command for when Alertmanager or tg-relay is down). Note in the "지금 울리는 알림" description that DailyJobFailed does not appear there (it is posted to Alertmanager directly) and D6 shows it.
6. **Catalogue and checks.** Every new metric is a `[[metric]]` row of `deploy/observability/metrics.toml` with its `source` (or a `record`). D6 joins the dashboard list of G8 and the other G-rules in `crates/xtask/tests/deploy/grafana.rs`; install.toml installs D6. Unit checks in `crates/xtask/tests/deploy/units.rs` pin `--vm 127.0.0.1:8428` on both handler units.
7. **Tests** (crates/daily-job-alert/tests, loopback fakes only): a fake VM receives the gauges with the right labels and values for fire and for resolve; `[not set]`/`infinity` values are omitted; a VM that answers 500 makes the handler exit 1 after the alert was posted; a refused unit posts to neither. Red first.
8. **Docs.** docs/operations/observability.md: §1 file table, §4 daily steps (look at D6 first), a new §12.x for D6, §12 header (D1~D6). ADR (next free number, after ADR-044) for "daily-job handler also pushes job metrics; D6 pipeline dashboard". registry/decisions.toml; regenerate docs/generated.

## Not in scope

Per-date content metrics and the daily-goal alert (branch b); collector/host/Grafana memory (branch c); changing any job's MemoryMax.
