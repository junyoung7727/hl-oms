# 01 Split D2 into collection health and a new D5 market-data dashboard

Status: ready-for-agent

Implement `.scratch/obs-md-dashboards/spec.md` "Required behaviour" 1–6 as one slice: D2 rewrite + D5 + install map + deploy checks (G8 and the new scale rule) + docs + ADR.

Done when: the deploy checks pass in CI, every D2/D5 expression runs against VictoriaMetrics, and §12 describes both dashboards.

## Comments
- Implemented in b1ea358 (expr::keeping, outer_call, bottomk), 49afbb1 (D2 rewrite, new D5, install, G8 D1–D5, G11 with tests), 83fcd6c (ADR-044, runbook §1/§7/§12.4/§12.10, glossary, decisions, docs/generated).
