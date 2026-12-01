# 01 md-archiver builds a date whose only open files are before the seal's first hour

Status: ready-for-agent

Spec: `../spec.md`.

## What to build

`date_state` (and the "date before" check in `build.rs`) treat open files of hours before the seal's first hour as outside the date's scope, using what the seal wrote in the lake. A day-sealed date then builds, and the dates after it stop chaining on it.

## Acceptance criteria

- [ ] Test (written first, fails on `654a2b8`): first hour = 03 of day 1; open files under `hour=02` of day 1; day 1 and day 2 day-sealed → `run` builds day 1 and day 2.
- [ ] Test: a date with an open file in an hour at or after the first hour still waits.
- [ ] Test: the pre-first-hour files still exist after the run.
- [ ] No existing test edited; full local gate passes.

## Comments

- Implemented in ddf5437 (red tests), 8e335f9 (fix: md_lake::seal::first_logged_hour, md-archiver date_state), 410d84a (ADR-041, docs).
