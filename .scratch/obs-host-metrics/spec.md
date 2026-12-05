# Collector, Grafana and host memory/CPU on D3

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

D3's memory panel lists only the observability tools; its own description says the collector and Grafana do not report memory. There is no CPU panel and nothing about the host: on 2026-12-05 00:3x KST the PC had 30 GiB RAM, 15 GiB available and swap 7/7 GiB used (`free -g`), invisible on every dashboard. The collector already pushes host-level `node_clock_offset_ms` (`crates/md-collector/src/obs.rs`).

## Required behaviour

1. **Collector pushes its own cgroup and process figures** every slow period (labels `venue`): `md_collector_memory_bytes` (cgroup v2 `memory.current` of its own unit, path from `/proc/self/cgroup`), `md_collector_memory_max_bytes` (`memory.max`, omitted when `max`), `md_collector_memory_peak_bytes` (`memory.peak` when present), `md_collector_cpu_seconds_total` (utime + stime of the process from `/proc/self/stat`, via `sysconf(_SC_CLK_TCK)` or a fixed 100 Hz only if the repo already assumes it). A read that fails omits that sample (like `free_known`), never stops collection.
2. **Collector pushes host figures** in the same period with label `host` as `node_clock_offset_ms` does: `host_memory_total_bytes`, `host_memory_available_bytes` (`MemAvailable`), `host_swap_total_bytes`, `host_swap_free_bytes` (`/proc/meminfo`), `host_load1` (`/proc/loadavg`), `host_cpu_seconds_total{mode}` for user, system, iowait, idle (`/proc/stat` first line, USER_HZ). Parsers are pure functions with tests on fixed text (including a missing field).
3. **Grafana self-metrics**: enable Grafana's `/metrics` on its loopback listener only if that does not expose it beyond what grafana.ini already exposes (check: Grafana is reachable through Tailscale Funnel on this PC, so `/metrics` must need auth or be disabled — if Grafana cannot serve it with basic auth, skip Grafana and say so). If enabled, add a scrape job to `victoriametrics/scrape.json` and Grafana to D3's memory panel and ObsMemoryNearCap with its MemoryMax.
4. **D3 panels**: memory % of cap now includes the collector (`md_collector_memory_bytes / md_collector_memory_max_bytes`); a CPU panel (cores used per component: collector from `rate(md_collector_cpu_seconds_total[5m])`, the stack from `rate(process_cpu_seconds_total[5m])` by job, host busy share from `host_cpu_seconds_total`); a host panel: available memory %, swap used %, load1. Daily-job memory stays on D6 (branch a).
5. **Alerts** (system.rules.json, thresholds 판단(모델 아님), vmalert-tool tests for fire / no fire): ObsMemoryNearCap also covers the collector (> 90 % of its max for 10 m, only when max is known); `HostMemoryLow` P2 when available < 10 % of total for 10 m; `HostSwapHigh` P3 when swap used > 80 % for 30 m. Say in each description what to do (§4 of the runbook).
6. **Catalogue, checks, tests**: metrics.toml rows; G-rules pass for D3; collector e2e test (`collector_pushes_metrics_and_logs` or a sibling) sees the new names with injected /proc text (no real host reads in tests; inject the readers the same way FreeSpace is injected). Red first.
7. **Docs**: §12 D3 section, §4 (what to do on HostMemoryLow / HostSwapHigh), ADR (next free number) "collector reports its own and the host's memory/CPU; no node_exporter", registry, docs/generated. Say in the ADR why not node_exporter (one more binary to install and keep; the collector already pushes the host clock) and that this is a default the owner may override.

## Not in scope

node_exporter; per-process CPU of the daily jobs beyond what branch a records from systemd; changing any MemoryMax.
