# P0-08: Review-added failure modes (third-party review, 9 findings)

- Date: 2026-11-29
- Driver: `rusqlite 0.32.1` (bundled SQLite), Windows 11 host + WSL2 Ubuntu
- Spec source: `docs/requirements/spec.md` (REQ-* IDs), dispositions in
  `docs/requirements/review/01..09-*.md`
- Evidence: `evidence/p0-08-*.jsonl`

The third-party review added failure modes beyond the original P0-01..07
scope. This document records which were verified by probe and which remain
explicitly unverified. Nothing below is reported as verified without evidence.

## Probe results

### R1 — WAL read-only open (`sqlite-readonly`)

Scenario: WAL DB created, last connection closed cleanly → `-wal`/`-shm`
deleted (confirmed absent on both platforms).

| Attempt | Windows | WSL2 |
| --- | --- | --- |
| `SQLITE_OPEN_READ_ONLY` open + SELECT | ok (returned 1) | ok (returned 1) |
| `SQLITE_OPEN_READ_WRITE` (no CREATE) + `PRAGMA query_only=ON`: SELECT ok, INSERT rejected ("attempt to write a readonly database") | ok | ok |

Finding: the feared `SQLITE_READONLY`/`SQLITE_CANTOPEN` failure did **not**
reproduce on bundled SQLite (3.5x, ≥3.22 semantics) because the data
directory is writable — SQLite can create `-shm`/`-wal` even for a
read-only-flagged connection. The review's recommended contract
(`READWRITE` without `CREATE` + `query_only=ON`) is still adopted in spec
(REQ-DATA-06) as the safer explicit contract, and it verified correctly:
reads succeed, writes are rejected.

Unverified: truly read-only filesystem / non-writable directory case
(where `READONLY` would fail but `query_only` connection semantics also
degrade); treated as an edge case for the storage ticket.

### R2 — transaction begin mode under contention (`sqlite-txmode`)

Writer holds `BEGIN IMMEDIATE`; contender `busy_timeout=1500ms`:

| Case | Windows | WSL2 |
| --- | --- | --- |
| DEFERRED tx: SELECT ok, then INSERT upgrade | `SQLITE_BUSY` (extended 5) in **0.015 ms** — busy_timeout not honored | same, 0.007 ms |
| `BEGIN IMMEDIATE` while writer active | waited ~1716 ms → `SQLITE_BUSY` | waited ~1505 ms → `SQLITE_BUSY` |
| `BEGIN IMMEDIATE` after writer COMMIT | ok in ~2.7 ms | ok in ~0.1 ms |

Confirms the review's premise exactly: deferred upgrade fails immediately
regardless of `busy_timeout`, while `BEGIN IMMEDIATE` properly waits on the
busy handler. REQ-DATA-07's `BEGIN IMMEDIATE` + per-connection
`busy_timeout` split is validated.

### R3 — disk-full failsafe

Already covered by P0-01 `max_page_count` proxy (`SQLITE_FULL`, reads stay
consistent, `integrity_check=ok`). New spec failsafe (REQ-DATA-16: stop
`samples`/`inventory` writes below 2×`total_budget_mib` free space) is a
policy layer, not a probe target.

Still unverified (carried forward, not success-claimed):
- Real physical ENOSPC (disk actually full) rather than the page-count proxy.
- Checkpoint/`-wal` growth behavior when the WAL itself cannot expand.
- Whether the 64 MiB threshold is sufficient headroom on Windows/NTFS
  (Defender-filtered writes are ~150× slower per P0-01/P0-07).

### R4 — observation ordering

Logic-level contract (REQ-DATA-08: `started_at` ordering + conditional
UPDATE). No probe needed; covered by storage-layer unit tests in the
implementation ticket.

### R5 — WSL → Windows `res.exe` failure modes (`interop-missing`)

| Case | Windows | WSL2 |
| --- | --- | --- |
| Nonexistent exe spawn | `Err(program not found)` in ~2 ms | `Err(os error 2)` in ~207 ms |
| `cmd.exe /c exit 3` | exit code 3 propagated, ~19 ms | exit code 3 propagated, ~63 ms |

Missing binary fails fast on both sides (no hang). WSL interop adds
~200 ms resolution overhead consistent with P0-03. The spec contract
(REQ-WSL-02: independent ~1000 ms deadline, `HOST_CAPACITY_UNKNOWN`
fallback, exit 0 for WSL-local state) is implementable; the timeout value
itself is a policy choice validated by these latencies.

### R6 — `refresh --json` action field

Output contract only (REQ-CLI-05); no probe applicable.

### R7 — Plugin ephemeral state GC

Storage hygiene contract (REQ-PLG-06); no probe applicable. Implementation
ticket owns TTL sweep + AT-22 evidence.

### R8 — Task Scheduler console window (`console-window`, schtasks)

Probe reports `GetConsoleWindow()` / `IsTerminal` state.

| Launch context | console_window_absent | stdout_is_terminal |
| --- | --- | --- |
| Agent shell (non-interactive) | true | false |
| Task Scheduler, interactive principal (`LogonType Interactive`) | **false** — console allocated | false (redirected) |

Confirmed: a `console`-subsystem exe launched by Task Scheduler in the
interactive session gets a console window allocated — the review's flash
concern is real. S4U (`LogonType S4U`, "run whether logged on or not")
task registration was attempted and **denied with 0x80070005** on this
non-elevated account; it likely requires one-time elevation or admin.
`conhost --headless` was tried as a windowless host and did not yield a
usable capture path.

Conclusion for implementation: the scheduler integration must either
(a) register the collection task with an S4U/non-interactive principal
(setup-time elevation), or (b) launch through a windowless host. This is
now an explicit acceptance item (REQ-OPS-01, Phase 6 checklist) rather than
an unverified assumption. Exact mechanism is decided in the scheduler
ticket with this evidence.

### R9 — `CPU_SUSTAINED_HIGH` continuity

Diagnostic rule precision (REQ-DIA-04). No probe applicable; unit test
specified in spec acceptance notes.

## Summary

- Verified by probe: R1 (both open modes behave as spec'd), R2 (exact
  failure-mode confirmation), R5 (fast failure, exit-code propagation),
  R8 (console allocated under interactive task; S4U needs elevation).
- Policy/contract items needing no probe: R4, R6, R7, R9.
- Carried-forward unverified: real ENOSPC, WAL-growth-under-full-disk,
  64 MiB headroom adequacy on Windows, read-only-filesystem DB open edge.
