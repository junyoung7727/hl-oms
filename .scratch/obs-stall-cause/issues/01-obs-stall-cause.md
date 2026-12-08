# 01 One VmalertIterationMissed line with the stall cause

Status: ready-for-agent

Implement `.scratch/obs-stall-cause/spec.md` "Required behaviour" in full as one slice.

Done when: the local gate (CI steps) passes, the changed rule and new D3 expressions run against the live VictoriaMetrics read-only (or parse, for names this branch adds), vmalert-tool tests cover one-alert / no-alert, and the runbook describes the cause line.

## Comments
