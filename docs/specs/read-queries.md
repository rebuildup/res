# Read-query contract

Implements: `REQ-CLI-01`, `REQ-CLI-02`, `REQ-SYS-04`, `REQ-DATA-09/11/13`.
Source: `docs/requirements/spec.md` §5.2, §15; `cli.md` for envelope and
exit codes (this file does not repeat them).

## Commands

| Command | Data |
| --- | --- |
| `res status` | per-category freshness/last outcome/timestamps + all findings |
| `res disk [--top N] [--volume X] [--since D]` | latest volume snapshot + per-root storage-inventory top-N + optional per-volume `storage.available_bytes` stats + (WSL only) Windows host reference `wsl_host` |
| `res cpu [--since D]` | latest `cpu.*` metrics + optional stats |
| `res memory [--since D]` | latest `memory.*` metrics + optional stats |
| `res ssh [--host H]` | per-configured-host latest probe status, failures, `next_probe_at`, freshness |

All accept `--json`. `--since` accepts the shared duration syntax.
`--volume` is a substring match on mount point, volume key, or inventory
root key. `--top` limits displayed inventory entries per root (default
10; contract: `inventory-collector.md`). Inventory rows come from each
root scope's latest *data* observation and carry outcome + scan
completeness — partial scans are shown as partial (AT-12).
`--host` on `ssh` matches the configured alias exactly; probe rows come
from each host scope's latest *data* observation and `not_checked`
deferrals are shown as such (contract: `connectivity-collector.md`).

## Read purity (REQ-CLI-01)

Commands open `Db::open_query` only: no measurement, no SSH, no FS scan,
no schema/config/scheduler changes, no implicit re-collection
(REQ-COL-02). Missing DB → exit 3; unusable/corrupt → exit 4; invalid
config → exit 1.

## Freshness and availability (REQ-DATA-11/13)

Every observation entry carries `observed_at`, `availability`
(`available`/`unavailable`), `freshness` (`fresh`/`stale`/`unknown`),
and `quality`. NULL sample values surface as `unavailable` — never
coerced to 0. DB read time and observation time are distinct fields.

When the latest *attempt* failed, read paths use
`latest_data_observation` (newest `success`/`partial`) so the last good
snapshot stays visible, marked with its own (possibly stale) freshness.

## Aggregation (REQ-SYS-04, spec §5.3)

`--since` returns per-metric `SampleStats`: `count`, `min`, `max`,
`avg`, `first/last_value`, `first/last_at`, `delta` (period change).
`avg` is the **arithmetic mean of sample values, not time-weighted** —
the JSON field `aggregation` and human output state this explicitly.
`cpu.counter.*` samples are internal plumbing and are not shown by
`res cpu`.

Observation gaps are never interpolated: stats cover only stored points,
and `count` reveals sparse coverage.
