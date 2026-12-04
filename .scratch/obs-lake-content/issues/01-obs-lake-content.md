# 01 Lake content per date: L1 freshness, rows, duplicates, parse errors, distribution, and the daily goal alert

Status: ready-for-agent

Implement `.scratch/obs-lake-content/spec.md` "Required behaviour" in full as one slice.

Done when: the local gate (CI steps) passes, every new dashboard expression runs against the live VictoriaMetrics read-only (returns data where data exists), new vmalert rules pass vmalert-tool tests, and the runbook describes the change.

## Comments
- 2026-12-05 (implementing agent, claude-opus-5-5): spec items 1–8 done in c7d08e7 (md-archiver --vm, per-date content metrics), 585dd04 (unit --vm and loopback-only network, deploy rule U26), 986a33d (LakeDailyIncomplete, R6, vmalert-tool tests, catalogue rows), b524f74 (baseline records), e53a48b (D6 freshness and content rows, D2 bytes per message, D5 spread vs baseline, G8 goal pin, G11 on D6), c424c5f (ADR-046, A-29, U-25, runbook, md-archiver doc, glossary, docs/generated). Report: /home/junyoung/.buzz/.scratch/obsgaps/b/impl_report.md.
