# Collector orchestration contract

Implements: `REQ-COL-01`..`REQ-COL-07`, `REQ-PRN-02`, `REQ-PRN-03`.
Source: `docs/requirements/spec.md` §4.2; Phase 0: `P0-04-scheduler.md`.

## Entry points

- `res collect [category]` — invoked by the OS scheduler. Runs enabled
  categories that are due (`next_due_at` absent or passed). Missed runs
  during sleep are not replayed; the next invocation collects once
  (REQ-COL-06).
- `res refresh [system|runtime|inventory|connectivity|all]` — explicit
  update, separated from the read path (REQ-COL-03, REQ-CLI-03). No arg
  means `system`; there is no `--force`.

Neither read commands (`status`, `disk`, …) nor plugin hooks ever trigger
collection (REQ-COL-02, REQ-PRN-03).

## Per-category execution (`run_category`)

1. Skip when the category is disabled in config.
2. Acquire `<data-dir>/locks/<category>.lock` (non-blocking `try_lock`).
   Held → `skipped_in_progress`. The lock is per category, so categories
   never block each other (REQ-COL-04); it is collector-internal and is
   never used to coordinate agents or dev processes.
3. Scheduled runs skip when not due; manual runs skip when the category's
   newest `last_success_at` is younger than `MIN_REFRESH_INTERVAL_MS`
   (60 s) → `reused_fresh`.
4. `observe` runs with **no DB transaction held** and a deadline
   (`deadline_seconds` from config). Collectors MUST finish measurement by
   the deadline and return partial results rather than exceed it.
5. Returned batches commit via `Db::commit_batch` (single `BEGIN
   IMMEDIATE` each). `next_due_at` is set to `finished_at + interval`.
6. `ObserveError` still commits a failed observation batch
   (`outcome=failed`, `error_code=collection_failed`) so staleness and
   failures stay visible (REQ-DATA-10/11).

## Actions (`refresh --json`, review R6)

`executed` | `reused_fresh` | `skipped_in_progress` | `skipped_not_due` |
`failed`. `collect` uses the same vocabulary; `skipped_not_due` appears
only there.

## Agent-count independence (REQ-COL-05, REQ-PERF-03)

Collection frequency is driven solely by the OS schedule and explicit
`refresh`; nothing in the read/plugin path increments measurement counts.

## Scheduler registration

OS-standard schedulers invoke `res collect` (Windows Task Scheduler, WSL
systemd user timer, macOS launchd, Linux systemd user timer). Registration
is `setup`'s job (`lifecycle.md`, pending); this module only provides the
entry point.
