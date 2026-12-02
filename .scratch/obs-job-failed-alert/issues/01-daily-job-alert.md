# 01 A failed daily job posts DailyJobFailed (P2) to Alertmanager

Status: ready-for-agent

Implement `.scratch/obs-job-failed-alert/spec.md` "Required behaviour" 1–13 as one vertical slice: handler + unit + `OnFailure=`/`OnSuccess=` on the four jobs + install map + deploy checks + handler tests + D3 panel + docs + ADR.

Done when: the deploy checks and the handler tests pass in CI, and §4/§8/§9 say what the owner sees and installs.

## Comments
