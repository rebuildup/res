# Context command contract

Implements: `REQ-PRN-06`, agent-facing half of `REQ-CLI-06`/`REQ-SEC-03`.
Source: `docs/requirements/spec.md` §5.2/§21.2 (`context` = agent-facing
short state summary); input doc §21.2/§24 (Plugin consumes `res context`).

`res context` is a pure read command (REQ-CLI-01): it opens the query-side
DB, derives diagnostics, and renders a compact summary. It never measures,
probes SSH, scans the filesystem, or mutates state. On WSL it performs the
same bounded `res.exe` host reference query as `status`/`disk`
(`wsl-interop.md`); a failure surfaces as `HOST_CAPACITY_UNKNOWN`, never as
a command error.

## Purpose

One invocation gives an agent (or human) the current state without
re-running per-domain queries: per-category collection health, headline
metrics, the largest known dev artifacts, SSH reachability, and all
active findings. The Plugin layer (#17) is the intended consumer; the CLI
stays usable standalone.

## Data vs. instructions (REQ-SEC-03)

- `data` contains observed facts only: categories, headline metrics,
  inventory highlights, SSH rows. Nothing in `data` is an instruction.
- `findings` carry `cli` fields that are *suggested read commands*
  derived from observed data — never action commands, never executed.
- Human output separates the sections visually: facts first, findings,
  then a `suggested checks (derived from observed data)` block.
- All externally-sourced strings pass through `sanitize_field`
  (ANSI stripped, control characters removed) at view construction;
  `--json` additionally deep-sanitizes `data` and `findings` before
  serialization (`output::sanitize_json`).

## `data` payload (`--json`)

```json
{
  "categories": [ { "category", "scope_key", "freshness",
                    "last_outcome", "last_attempt_at",
                    "last_success_at", "next_due_at" } ],
  "headline": {
    "cpu.usage_pct":        { "value", "unit", "observed_at", "freshness" },
    "memory.available_bytes": { ... },
    "memory.used_pct":        { ... },
    "disk_fullest_volume":  { "mount_point", "used_pct",
                              "available_bytes", "total_bytes",
                              "observed_at", "freshness" }
  },
  "ssh": [ { "host", "status", "probe_kind", "duration_ms",
             "consecutive_failures", "next_probe_at",
             "observed_at", "freshness" } ],
  "inventory_highlights": [ { "root_key", "observed_at", "freshness",
                              "entries": [ { "path", "category",
                                             "apparent_bytes",
                                             "allocated_bytes",
                                             "size_quality",
                                             "last_modified_at" } ] } ],
  "findings_by_severity": { "info": 0, "warning": 0, "critical": 0 }
}
```

Rules:

- `categories` is identical in shape to `res status` (shared
  `category_statuses`); freshness uses the newest success per category,
  outcome/timestamps the most recent attempt.
- `headline` metrics are the latest host-scope samples; each carries its
  own `observed_at`/`freshness`. Absent metrics serialize as `null`.
- `disk_fullest_volume` is the volume with the highest `used_pct` in the
  latest system observation; `null` when no volume data exists.
- `ssh` lists every configured host (deduplicated), including `never`
  rows for hosts without a probe yet. `~/.ssh/config` is never
  enumerated (REQ-CON-01).
- `inventory_highlights` shows the top 3 entries per inventory root by
  stored order (`inventory_snapshots` ordering), only for roots that
  have a data observation. Sizes are estimates, not guaranteed
  reclaimable space (input doc §23.1).
- `findings` (envelope) contains the full diagnostic set — the same
  rules as `status`, i.e. all `diagnostics::evaluate` codes plus
  `HOST_CAPACITY_UNKNOWN` on WSL. `findings_by_severity` is a count
  summary for cheap scanning.
- `issues` (envelope) is always empty for `context`: read commands
  either return data or fail with an exit code; degraded states are
  expressed as findings, not issues.

## Human output

Sections in order: environment header, category freshness/outcome lines,
headline metrics, largest known dev artifacts, SSH hosts, findings,
suggested checks. Timestamps in headline rows are epoch ms in JSON;
human output keeps the compact `res status`-style rendering.

## Exit codes

Same contract as other read commands (cli.md §exit codes): `0` on
success regardless of finding severity; `3` when the DB does not exist;
`4` when the DB is unusable; `1` on runtime error; `2` on bad args.
