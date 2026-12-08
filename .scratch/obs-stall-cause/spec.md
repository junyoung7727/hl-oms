# One VmalertIterationMissed line, with the reason the PC stalled

Status: ready-for-agent

## Owner instruction

Owner (junyoung), DM 2026-12-08 19:20 KST, about the Telegram message below: "저렇게 반복적으로 뜰게 아닌 것 같은데. 그리고 멈춘이유도좀 표시해주면 안되나. 메모리떄문이다 뭐 떄문이다" — the same line must not repeat, and the alert must say why the PC stalled (memory, or what else).

The message he got (2026-12-08, one Telegram message, six identical lines):

```
[MON P2] VmalertIterationMissed 해소
- (해소) vmalert가 규칙 평가 주기를 놓쳤다. 그동안 알림이 늦다. 저장소 응답 시간과 vmalert 메모리를 본다. (12-08 07:37:10 UTC)
... (5 more identical lines, start times 07:37:00–07:37:40)
```

## Why (measured on the owner's Linux PC, 2026-12-08)

- 16:37:35 and 16:44:44 KST the kernel ran the global OOM killer (`journalctl -k`: `constraint=CONSTRAINT_NONE`, `global_oom`; killed chrome 2.0 GB anon, then python of `rl-data-t4.service` 5.8 GB anon). Memory 30 GiB and swap 8 GiB were full. For 2–3 minutes before each kill the PC hardly ran: a vmalert log line stamped 16:41:56 was written at 16:44:44, and `vector(1)` timed out after 10 s.
- `host_memory_available_bytes` (pushed by md-collector, ADR-047) fell to 0.5 GiB at 07:42–07:44 UTC and 0.8 GiB at 07:36–07:37 UTC. So the existing host metrics already saw it; no alert or text said so. `HostMemoryLow` did not fire: it needs 10 minutes.
- `vmalert_iteration_missed_total` has one series per rule group (labels `group`, `file`). The rule `increase(vmalert_iteration_missed_total[10m]) > 0` makes one alert per group; Alertmanager groups by `alertname`, `venue`, `unit`, so all of them land in one message as identical lines (the summary has no group in it).
- md-collector: 0 reconnects, 0 order-book sequence gaps, but `md_recv_lag_ms` reached 72,955 ms: the process was frozen too.
- The kernel (7.0) has PSI: `/proc/pressure/{cpu,memory,io}` exist with `some` and `full` lines (`total=` in microseconds). `/proc/vmstat` has `oom_kill` (count of all OOM kills since boot, including kills at a unit's own MemoryMax: 19 such kills of research units in 12-01..12-08 vs 4 global ones).

## Required behaviour

1. **VmalertIterationMissed is one alert.** Aggregate away `group`/`file` (and the vmalert `job`/`instance`), so one stall gives exactly one alert and one Telegram line, whatever number of groups missed. The summary says how many rule groups missed (the value) in plain Korean. Keep P2, no `for`. vmalert-tool tests: several groups missing at once → exactly one alert; none missing → none.
2. **md-collector pushes stall and OOM figures** every slow period with label `host` (as the other `host_*` in `crates/md-collector/src/host.rs`, ADR-047): `host_pressure_stall_seconds_total{host, resource="cpu"|"memory"|"io", kind="some"|"full"}` from the `total=` field of each line of `/proc/pressure/<resource>` (microseconds → seconds), and `host_oom_kills_total{host}` from `oom_kill` in `/proc/vmstat`. A missing file or line omits only that sample and never stops collection. Pure parser functions with tests on fixed text (including a missing `full` line, a missing file, garbage). Inject the files through the existing `ProcFiles` (no real /proc read in tests). The collector e2e test sees the new names.
3. **The alert says why.** VmalertIterationMissed's summary ends with a cause line computed at evaluation time from the last 10 minutes on this PC (vmalert annotation templates with `query`), for example:
   `원인 추정(이 PC, 지난 10분): 메모리 부족. 메모리 때문에 멈춘 시간 140초, 디스크 120초, CPU 30초. 남은 메모리 최저 0.5GiB(전체의 2%), 스왑 남은 최저 0.0GiB. 커널 강제 종료 2번(작업 상한에 걸린 것 포함).`
   - Stall seconds: `increase(host_pressure_stall_seconds_total{...}[10m])` with memory `full`, io `full`, cpu `some` (say in the docs why these kinds).
   - Lead word: the largest of the three if it is at least 5 s (판단(모델 아님)): memory → `메모리 부족`, io → `디스크가 느림`, cpu → `CPU 부족`. If none reaches 5 s: `이 PC는 멈추지 않았다: VictoriaMetrics·VictoriaLogs 자체를 본다`. If the host series are absent (collector down or not yet upgraded): `원인 정보 없음(수집기가 PC 지표를 올리지 않음)`. The template must never fail to render because a query returned nothing.
   - Minimum available memory and swap free from `min_over_time` over 10 m; OOM kills from `increase(host_oom_kills_total[10m])`, rounded.
   - Verify the template: vmalert-tool tests if they support `query` in annotations; otherwise `vmalert -dryRun` plus a rendered example against the live VictoriaMetrics (read-only) for the 2026-12-08 07:35–07:45 UTC window using the metrics that exist there, and say which check was used.
4. **Checks keep up.** If the deploy checker (R1/R3/R4 etc. in crates/xtask) reads only `expr`, extend it so metric names, labels and functions inside annotation `query` templates pass the same checks (a planted unknown metric in an annotation query must fail). If that is impractical, say why in the report and in §11/§14 of observability.md.
5. **D3 panel** "이 PC가 무엇 때문에 멈췄나": stall seconds per minute per resource (memory full, io full, cpu some) and OOM kills, with the **무엇 / 정상 / 이상할 때** description style of D3, naming VmalertIterationMissed and HostMemoryLow. Passes the G-rules.
6. **Catalogue and docs.** metrics.toml rows; the alert table row and §4.2 of docs/operations/observability.md (what the cause line means and what to do for each lead word: memory → `systemd-cgtop -m`, stop research units, never stop trading units; io → `iotop`/disk; cpu → `top`); ADR-047 is not edited (ADRs are not changed): add a new ADR only if the repo requires one for new metrics, otherwise a decisions/registry entry as the repo does for small additions; docs/generated regenerated.

## Not in scope

Changing MemoryMax of any unit or the research jobs; OOMScoreAdjust of the observability units; Alertmanager routing or inhibit rules; a new alert besides the changed VmalertIterationMissed; the Telegram template.
