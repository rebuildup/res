# Diagnostics contract

Implements: `REQ-DIA-01`..`REQ-DIA-05` (initial rule set).
Source: `docs/requirements/spec.md` §5.1, §20 (input doc); review R9.

Diagnostics are derived deterministically from stored observations and
config thresholds at query time — nothing is persisted (spec §3.3).
No rule engine or DSL: rules are typed functions in `src/diagnostics/`.

## Finding shape (REQ-DIA-01)

```json
{
  "code": "DISK_LOW",
  "severity": "info|warning|critical",
  "target": "C:\\",
  "observed_at": 1730000000000,
  "freshness": "fresh|stale|unknown",
  "evidence": { },
  "message": "human-readable fact",
  "cli": "res disk --volume C:\\"
}
```

`evidence` carries observed facts only; `message` never asserts causality
(REQ-DIA-05). `cli` is a read command suggestion, never an action.
Severity order: `info` < `warning` < `critical`; output is sorted by
severity desc, then code, then target.

## Freshness boundary

`fresh` = newest *successful* observation is at most
`2 × interval_seconds` old (one missed period plus scheduler jitter);
older = `stale`; never observed = `unknown`. See `freshness.rs`.

## Implemented codes (this Work Unit)

| Code | Severity | Rule |
| --- | --- | --- |
| `DISK_CRITICAL` | critical | volume `available_bytes` ≤ crit threshold |
| `DISK_LOW` | warning | volume `available_bytes` ≤ warn threshold |
| `MEMORY_LOW` | warning/critical | `memory.available_bytes` ≤ thresholds |
| `WSL_CACHE_RETAINED` | info | WSL guest only: `memory.reclaimable_bytes` ≥ 8 GiB and ≥ 35% of `memory.total_bytes` — retained reclaimable memory (page cache + reclaimable slab) that WSL2 returns to the host only lazily (Issue #120) |
| `CPU_SUSTAINED_HIGH` | warning | see below |
| `DATA_STALE` | warning | newest data observation (`success` or `partial`) older than stale boundary, or no data ever and stale attempts |
| `COLLECTION_FAILED` | warning | newest attempt outcome = `failed` |
| `DISK_DECLINING` | info | `storage.available_bytes` dropped ≥ 1 GiB over trailing 24 h (≥2 samples) |
| `LARGE_BUILD_ARTIFACTS` | info | `rust-build-artifact` inventory entries ≥ 1 GiB apparent (latest data obs per root) |
| `LARGE_CACHE` | info | `package-cache` inventory entries ≥ 1 GiB apparent |
| `INVENTORY_INCOMPLETE` | warning | inventory observation `partial` or `inventory.scan.complete=0` |
| `SSH_UNREACHABLE` | warning | latest real probe status is a failure class (`timeout`, `connection_refused`, `dns_failure`, `proxy_failure`, `remote_command_failed`, `unknown_failure`) |
| `SSH_AUTH_FAILED` | warning | latest real probe status is `authentication_failed` or `host_key_error` |
| `HOST_CAPACITY_UNKNOWN` | warning | emitted by `status`/`disk` on WSL when the `res.exe` reference or VHDX backing correlation fails (live interop call, not `evaluate`) |

Thresholds (config `thresholds.*`, REQ-DIA-04):

- Disk warn: `available ≤ 20 GiB` **or** `≤ 10%`; crit: `≤ 5 GiB` **or**
  `≤ 2%`. The absolute-GiB arm applies only when `total ≥ 4 × threshold`
  so small system partitions are not judged by dev-volume absolutes.
- Memory warn: `available ≤ 2 GiB` **or** `≤ 10%`; crit: `≤ 512 MiB`
  **or** `≤ 3%`, same 4× guard.
- CPU: `cpu.usage_pct ≥ sustained_pct` (default 85%) for the newest
  `sustained_observations` (default 3) sample points, **all** within
  `stale_after` of now **and** every adjacent `observed_at` gap ≤
  `interval_seconds × max_gap_interval_multiple` (default 2). Any stale
  point, large gap (sleep/missed run/failure), sub-threshold value, or
  fewer points → no finding. This is the R9 continuity condition; a
  regression test covers the gap case.

## Codes emitted outside `evaluate`

`PORT_IN_USE` is emitted by `res ports --port <N>` only when a port was
explicitly queried and is occupied (#11, `read-queries.md`);
`HOST_CAPACITY_UNKNOWN` is emitted directly by `status`/`disk`/`context`
on WSL (#14, `wsl-interop.md`). Neither goes through `evaluate`.
`diagnostics::CODES` lists what `evaluate` covers; all `REQ-DIA-03`
codes are implemented.

## Surfacing

`res status` and `res context` emit all findings; `disk` emits `DISK_*`
plus the inventory codes (`LARGE_*`, `INVENTORY_INCOMPLETE`); `ports`
emits `PORT_IN_USE` plus staleness/collection codes; `ssh` emits
`SSH_*` plus staleness/collection codes; `cpu`/`memory` emit their
domain's subset plus staleness/collection codes; `status`/`disk`/
`context` on WSL may add `HOST_CAPACITY_UNKNOWN`.
Human output prints `[severity] CODE: message`; `--json` puts findings
in the envelope's `findings` array (deep-sanitized, REQ-SEC-03).
`res context` additionally reports `findings_by_severity` counts in
`data` (`context.md`).
