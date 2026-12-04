# 01 Daily jobs on the dashboards: result, duration, memory, CPU, daily volume (D6)

Status: ready-for-agent

Implement `.scratch/obs-daily-jobs/spec.md` "Required behaviour" in full as one slice.

Done when: the local gate (CI steps) passes, every new dashboard expression runs against the live VictoriaMetrics read-only (returns data where data exists), new vmalert rules pass vmalert-tool tests, and the runbook describes the change.

## Comments
- 2026-12-05 구현(Claude Opus 5.5): 873ac64 처리기 지표·단위 --vm, 9f08c1a 오류 줄 기록 규칙·카탈로그·D3, 44626ed D6·지표 목록·G8, 461e5f9 ADR-045·운영 문서·가정. 보고: .scratch/obsgaps/a/impl_report.md(작업 공간)
