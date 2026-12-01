# 01 Telegram relay for Alertmanager (X4 option 가)

Status: ready-for-agent

Implement `.scratch/obs-tg-relay/spec.md` "Required behaviour" 1–10 with the tests it lists, as one vertical slice: relay program + unit + install map + Alertmanager `api_url` + deploy check R11/U8 + docs + ADR.

Done when: the deploy check and the relay tests pass in CI, and the docs say how X1 installs and starts the relay.

## Comments
- 2026-12-02 implementation (Claude Opus 5.5, runner): 27a34d7 relay crate, 0eb11d3 guard tests, 6ed6a22 unit/install map/api_url/deploy checks R11·U8·U14·U6·U15·U18, 831966c U14 malformed-entry test, 0ee3187 ADR-042, A-25, observability.md, GLOSSARY, docs/generated. Status left for review.
