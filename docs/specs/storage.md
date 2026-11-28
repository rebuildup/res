# Storage contract

Implements: `REQ-DATA-05`..`REQ-DATA-13`, `REQ-PRN-01` (persistence side).
Source: `docs/requirements/spec.md` §3.2–3.4; review dispositions R1, R2, R4.
Phase 0 evidence: `docs/verification/phase0/P0-01-sqlite.md`,
`P0-08-review-failure-modes.md`.

## Driver and version (REQ-DATA-05)

`rusqlite 0.43` with `bundled` SQLite **3.54.1** (≥ required 3.51.3,
WAL Reset Bug fix included). The linked version is verifiable at runtime via
`Connection::query_row("SELECT sqlite_version()", ...)`; `doctor` reports it.
Do not judge compliance by crate version alone.

## File layout

`<data-dir>/resources.sqlite3` (+ `-wal`/`-shm` managed by SQLite, never
edited directly). See `configuration.md` for directory resolution.

## Connection contract (REQ-DATA-06/07)

Two connection kinds, never mixed:

| Kind | Open flags | Pragmas | busy_timeout |
| --- | --- | --- | --- |
| Writer | `READWRITE \| CREATE` | `journal_mode=WAL`, `synchronous=NORMAL`, `foreign_keys=ON`, `wal_autocheckpoint=256` | 3000 ms |
| Query | `READWRITE` (no `CREATE`) | `query_only=ON` only | 100 ms |

- Query connections never create the file, run migrations, or change journal
  settings. `SQLITE_OPEN_READONLY` is deliberately not used: in WAL mode it
  fails when `-shm`/`-wal` are absent (verified in P0-08, review R1);
  `query_only=ON` gives the same write protection while still working.
- All write transactions use `BEGIN IMMEDIATE` (deferred upgrade fails
  instantly with `SQLITE_BUSY` regardless of `busy_timeout` — P0-08, R2).
- Collection never runs inside a DB transaction; observations are stored in
  one short transaction after measurement completes.

## Schema (spec §3.3, `schema_meta.schema_version = 2`)

Tables: `environment`, `observations`, `samples`, `volume_snapshot`
(v2, Issue #9), `storage_inventory`, `process_snapshot`, `port_snapshot`,
`connectivity`, `collection_state`. Migrations are additive
(`CREATE TABLE IF NOT EXISTS`); v1 databases gain `volume_snapshot` on
the next writer open.
Logical model is fixed by spec; SQL types/indexes may evolve via additive
migrations only.

- Timestamps (`*_at`) are INTEGER UTC epoch **milliseconds**.
- `value`/`allocated_bytes`/`memory_bytes` etc. are nullable: unavailable is
  stored as NULL, never as zero or empty string (REQ-DATA-13).
- `process_snapshot` stores no command line or environment variables
  (REQ-SEC-02).

## Batch commit and freshness (REQ-DATA-08/09/11)

`Db::commit_batch` writes the observation header and all child rows in one
`BEGIN IMMEDIATE` transaction — partial batches are never visible.

`collection_state.latest_observation_id` advances only when the new batch's
`started_at` is `>=` the current latest's `started_at` (review R4). Older
batches are still recorded in `observations` but cannot rewind the pointer.
`last_attempt_at`/`last_outcome` track the newest attempt;
`last_success_at` tracks the newest *successful* observation and is not
degraded by later failures.

Availability (`available`/`unavailable`/`unsupported`), Freshness
(`fresh`/`stale`/`unknown`), and last outcome (`success`/`partial`/`failed`/
`never`) are independent dimensions (REQ-DATA-11).

## Error taxonomy (REQ-DATA-10)

`StorageError`: `Missing` (no DB file — query side only), `Corrupt`,
`Busy`, `Full` (`SQLITE_FULL`), `Migration`, `Other`. Query open never
auto-deletes or recreates the DB; recovery is an explicit maintenance
operation. Mapping to CLI exit codes: `Missing`→3, storage failures→4.

## Capacity notes

`max_page_count` cannot be reset below the current page count (P0-01); any
cap management must set explicit values ≥ current size. Retention/GC policy
is the storage-budget Work Unit's contract (`retention.md`, pending).
