# 01 md-archiver: push each book hour when it is complete (bounded memory, byte-identical L1)

Status: ready-for-agent

Implement `.scratch/archiver-stream/spec.md` "Required behaviour" in full as one slice.

Done when: the local gate (CI steps) passes, the new tests prove byte-identical output against the origin/main path, the manual memory test and the real-data run (or the recorded reason it was skipped) are in the report, and docs/operations/md-archiver.md describes the new memory model.

## Comments

- 2026-12-05 implementation (runner, Claude Opus 5.5): 4ed9d90, da49c1c, eafebc9, 34916e2, 258e230, 0a79fbd, 89b2324 and this comment's commit; report .scratch/archstream/a/impl_report.md (outside the repo).
