# 01 A failed daily job posts DailyJobFailed (P2) to Alertmanager

Status: ready-for-agent

Implement `.scratch/obs-job-failed-alert/spec.md` "Required behaviour" 1–13 as one vertical slice: handler + unit + `OnFailure=`/`OnSuccess=` on the four jobs + install map + deploy checks + handler tests + D3 panel + docs + ADR.

Done when: the deploy checks and the handler tests pass in CI, and §4/§8/§9 say what the owner sees and installs.

## Comments
- 2026-12-03 (implementing agent, claude-opus-5-5): items 1–13 done in 16a7f5e (handler crate daily-job-alert), ac51e7f, a12db2b, e5bb99b (unit hooks, handler units, install map, deploy rule U25), 3c97ed8, 6461028 (handler guards and tests after mutation), 4c3450b (D3 panel, G6), 12aa76b (ADR-043, A-26, runbook, docs/generated). Report: /home/junyoung/.buzz/.scratch/obsjobs/a/impl_report.md.
