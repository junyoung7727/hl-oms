# 01 Lake content per date: L1 freshness, rows, duplicates, parse errors, distribution, and the daily goal alert

Status: ready-for-agent

Implement `.scratch/obs-lake-content/spec.md` "Required behaviour" in full as one slice.

Done when: the local gate (CI steps) passes, every new dashboard expression runs against the live VictoriaMetrics read-only (returns data where data exists), new vmalert rules pass vmalert-tool tests, and the runbook describes the change.

## Comments
