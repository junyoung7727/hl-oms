# 02 lake_seal_lag_hours ignores hours before the seal's first hour

Status: ready-for-agent

Spec: `../spec.md`.

## What to build

`unsealed_hours` (or its caller in `md-collector/src/obs.rs`) skips hours before the seal's first hour, from the same lake record as ticket 01.

## Acceptance criteria

- [ ] Test (written first, fails on `654a2b8`): open files under the hour before the first hour, all later hours sealed → no unsealed hour, lag 0.
- [ ] Test: an unsealed hour at or after the first hour is still listed (existing `tests/unsealed.rs` keeps passing).
- [ ] Lake with no seal record yet (fresh install, seal never ran): behaviour stated in the spec and tested.
- [ ] No existing test edited; full local gate passes.

## Comments

- Implemented in 7537301 (red tests), 0f96601 (fix: unsealed_hours), 598acac (test fix), 410d84a (ADR-041, docs).
