# Phase 0 — technical verification

Purpose: resolve the technical unknowns that gate the `res` implementation
design, before product code is written. Each probe lives under
`phase0/probes/` as a reproducible Rust crate; raw outputs and summaries are
committed under this directory.

## Scope

Derived from the implementation plan's Phase 0 and the third-party review's
added failure modes (canonical spec: `docs/requirements/spec.md`, review
dispositions: `docs/requirements/review/`):

| ID | Question | Status |
| --- | --- | --- |
| P0-01 | SQLite concurrent access, WAL behavior, and disk-full behavior with the intended driver/settings | done — `P0-01-sqlite.md` |
| P0-02 | OS-specific measurement means on Windows (perf counters / PDH) and WSL2 (procfs) | done — `P0-02-os-metrics.md` |
| P0-03 | Windows/WSL interop boundaries for a single `res` invocation | done — `P0-03-wsl-interop.md` |
| P0-04 | Scheduler options (Task Scheduler vs WSL cron/systemd) for periodic collection | done — `P0-04-scheduler.md` |
| P0-05 | Existing agent runtimes' hook capabilities (Claude Code, Codex, OpenCode, Devin) | done — `P0-05-agent-hooks.md` |
| P0-06 | Storage scanning cost/behavior on realistic trees | done — `P0-06-storage-scan.md` |
| P0-07 | Cumulative execution cost of the intended collection loop | done — `P0-07-cumulative-cost.md` |
| P0-08 | Review-added failure modes | done — `P0-08-review-failure-modes.md` |

Rules:

- Record the exact environment (OS build, tool versions, driver versions) with
  each result.
- Unverified items stay `unverified`; do not report success without evidence.
- Probe code is verification tooling, not product code; it may live outside
  the shipped crate and is excluded from release artifacts.
