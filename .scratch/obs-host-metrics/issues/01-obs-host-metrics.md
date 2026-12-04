# 01 Collector, Grafana and host memory/CPU on D3

Status: ready-for-agent

Implement `.scratch/obs-host-metrics/spec.md` "Required behaviour" in full as one slice.

Done when: the local gate (CI steps) passes, every new dashboard expression runs against the live VictoriaMetrics read-only (returns data where data exists), new vmalert rules pass vmalert-tool tests, and the runbook describes the change.

## Comments
