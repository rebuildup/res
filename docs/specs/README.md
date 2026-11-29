# Specifications

Implementation-facing contracts derived from `docs/requirements/spec.md`.
Each contract file names the `REQ-*` IDs it implements and the acceptance
conditions that verify it. Do not restate requirements prose here; reference
the requirement IDs.

Contract files are created by the implementation Issues derived in Issue #3.

| File | Scope | Issue |
| --- | --- | --- |
| `cli.md` | Command surface, options, exit codes, JSON envelope, output sanitization | #6 |
| `configuration.md` | Config schema, OS data/config dirs, data layout, path expansion, identity | #6 |
| `storage.md` | SQLite driver/version, connection kinds, schema, batch commit, freshness, error taxonomy | #7 |
| `collector.md` | Collection pipeline: locks, due/reuse checks, deadlines, actions, entry points | #8 |
| `refresh.md` | `res refresh` targets, actions, and exit semantics | #8 |
| `system-collector.md` | System observation: platform adapters, metrics, volume selection, CPU counter deltas | #9 |
| `read-queries.md` | `status`/`disk`/`cpu`/`memory` read path, freshness/availability, `--since` aggregation | #9 |
| `diagnostics.md` | Finding shape, freshness boundary, thresholds, implemented diagnostic codes | #9 |
| `retention.md` | Retention windows, capacity budgets, low-frequency maintenance, disk-pressure failsafe | #10 |
| `runtime-collector.md` | Process/port/NIC observation, interval CPU%, port ownership, per-interface counters | #11 |
| `inventory-collector.md` | Configured-root capacity scan, size measurement, deterministic classification, completeness contract | #12 |
| `connectivity-collector.md` | Configured-host SSH probes, status classification, backoff, `res ssh` read path | #13 |
| `wsl-interop.md` | Windows/WSL canonical separation, `res.exe` host reference, VHDX backing correlation, `HOST_CAPACITY_UNKNOWN` | #14 |
| `context.md` | `res context` agent-facing summary: data vs. instructions, payload shape, sanitization | #15 |
| `scheduler.md` | OS scheduler registration: Windows task + hidden wrapper, systemd user timer, idempotency, failure isolation | #16 |
| `lifecycle.md` | `setup`/`doctor`/`uninstall` steps, doctor check table, data-retention defaults | #16 |
| `plugin.md` | `res hook` runtime adapter: events, budgets, dedup state/GC, fail-open | #17 |
| `distribution.md` | crates.io + GitHub Releases distribution contract, package metadata, release/publish procedure | #67 |
