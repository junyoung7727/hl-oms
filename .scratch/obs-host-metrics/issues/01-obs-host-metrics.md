# 01 Collector, Grafana and host memory/CPU on D3

Status: ready-for-agent

Implement `.scratch/obs-host-metrics/spec.md` "Required behaviour" in full as one slice.

Done when: the local gate (CI steps) passes, every new dashboard expression runs against the live VictoriaMetrics read-only (returns data where data exists), new vmalert rules pass vmalert-tool tests, and the runbook describes the change.

## Comments
- Implemented in 94bd559 (collector host.rs, e2e), a085d1b (rules, vmalert tests, catalogue, R9), d673008 (D3 panels, G8), c47f023 (grafana.ini [metrics] off, G2), b062716 (ADR-047, runbook, registry, docs/generated), 3b19ffa (host tests for two guards). Grafana is not scraped: it has no loopback listener; its /metrics is turned off (U-27).
