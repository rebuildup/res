# Retention, capacity budget, and failsafe contract

Implements: `REQ-DATA-14`, `REQ-DATA-15`, `REQ-DATA-16`, `REQ-PRN-07` (storage side).
Source: `docs/requirements/spec.md` §3.5, §13; review disposition R3.
Depends on: `storage.md` (schema), `collector.md` (post-collection hook).

## Retention policy (REQ-DATA-14)

`src/storage/retention.rs::apply` runs inside one `BEGIN IMMEDIATE`
transaction after each collection (see `collector.md`), deleting:

| Table | Rule |
| --- | --- |
| `samples` | delete `observed_at < now - 7d`; numeric history only, bounded at 7 days |
| `storage_inventory`, `process_snapshot`, `port_snapshot`, `volume_snapshot` | keep only rows of the latest *data* observation (`latest_data_observation`: newest success/partial) |
| `connectivity` | keep latest result + rows of observations started within 7 days |
| `observations` | delete `finished_at < now - 7d`, except the latest-data observation header |

Collector execution state (`collection_state`) is outside retention scope —
it is bounded by category count, not time.

## Capacity budget (REQ-DATA-15)

Budgets live in `storage` config (`docs/specs/configuration.md`):

- `db_budget_mib` = 16 MiB — main DB file trigger for `VACUUM`.
- `total_budget_mib` = 32 MiB — data directory budget; the failsafe threshold
  derives from it.
- `failsafe_min_free_mib` = 64 MiB = `2 * total_budget_mib` (REQ-DATA-16).

`src/capacity.rs::report` accounts for `resources.sqlite3`, `-wal`, `-shm`
and other files in the data directory so budget pressure is diagnosable
from `res status`/`res doctor` output.

## Maintenance (REQ-DATA-16)

`Db::maybe_maintain` runs at most once per `MAINTENANCE_INTERVAL_MS`
(24 h), tracked in `schema_meta.last_maintenance_at`:

1. `PRAGMA wal_checkpoint(TRUNCATE)` — always.
2. `VACUUM` — only when the main DB file exceeds `db_budget_mib`.
   `max_page_count` is set at open time as a hard cap; free pages are reused
   before any VACUUM.

Both steps are best-effort: failures are reported as `notes` in the refresh
report and never fail the collection.

## Disk-pressure failsafe (REQ-DATA-16, R3)

`src/capacity.rs::failsafe_active` checks free space on the volume holding
the data directory once per `res refresh` invocation, before collecting.

- Free space **unknown** (query failed) → failsafe **off**: a transient
  probe failure must not silently disable collection.
- Free space `< failsafe_min_free_mib` → failsafe **on**.

While active, `Db::commit_batch`:

- drops bulk row payloads (`samples`, `storage_inventory`,
  `process_snapshot`, `port_snapshot`, `connectivity` rows);
- still writes the `observations` header with outcome `Partial` and
  `error_code = "failsafe_disk_critical"`;
- still updates `collection_state` last-attempt metadata.

This preserves the previous snapshot's readability and keeps the failure
diagnosable, per R3. The flag is surfaced in the refresh JSON/report as
`failsafe_active`, and `res status` exposes capacity/failsafe fields.
