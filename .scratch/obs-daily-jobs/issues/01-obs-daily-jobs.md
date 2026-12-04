# 01 Daily jobs on the dashboards: result, duration, memory, CPU, daily volume (D6)

Status: ready-for-agent

Implement `.scratch/obs-daily-jobs/spec.md` "Required behaviour" in full as one slice.

Done when: the local gate (CI steps) passes, every new dashboard expression runs against the live VictoriaMetrics read-only (returns data where data exists), new vmalert rules pass vmalert-tool tests, and the runbook describes the change.

## Comments
