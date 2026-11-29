# Cumulative cost measurement (REQ-PERF-02, AT-30 partial)

Representative-window measurement on the release binary
(`target/release/res.exe`, Windows 11 x86_64). A literal 24 h soak was
not run inside this session; the live DB additionally contains
scheduler-driven history accumulated over the verification period.

## Observation volume (live DB, ~1.6 h window)

Source: `%LOCALAPPDATA%/res/resources.sqlite3` (schema v3), read-only
query at verification time.

| Table | Rows |
| --- | --- |
| observations | 20 (system 9, runtime 7, inventory 1, connectivity 3) |
| samples | 847 |
| process_snapshot | 490 |
| port_snapshot | 149 |
| interface_snapshot | 56 |
| volume_snapshot | 2 |
| connectivity probes | 0 (no hosts configured in production config) |

DB file size: **528,384 bytes (~0.5 MiB)** including WAL-free state.
Budgets: `db_budget_mib = 16`, `total_budget_mib = 32` — utilization
≈3 % of DB budget after ~1.6 h. Retention already removed 2 rows during
the window (`refresh.json` maintenance note).

## Command latency (release build, this machine)

| Command | Wall time |
| --- | --- |
| `res status --json` | ~50 ms (100 invocations ≈ 5.0 s total) |
| `res context --json` | ~46 ms |
| `res hook claude-code` (stdin JSON) | ~88 ms |
| `res collect` (all 4 categories, isolated env) | ~0.18 s |
| `res refresh system --json` (`reused_fresh`) | < 50 ms |

The scheduled task fires every 4 min (Issue #39: `TICK_SECONDS=240`,
bounded by the freshness contract — worst-case observation gap
`300 s interval + 240 s tick + run` ≈ 541 s < 600 s stale boundary);
each run spawns `res.exe collect`, which exits early when no category
is due. Worst-case spawn cost is bounded by the due-check path
(~50–90 ms); actual measurement work only runs at category intervals
(system 300 s, runtime 600 s, inventory 3600 s, connectivity 900 s
per `config.toml`).

## Notification cost

- Hook invocations emit output only on state change; 20 repeated
  `UserPromptSubmit` events produced **0** stdout notifications.
- Notification size capped at 512/1024/2048 bytes by kind
  (`plugin.md`); observed SessionStart payload ≈ 350 bytes.
- Dedup state is one small JSON file per session under
  `ephemeral/`, GC'd at 24 h TTL (verified live).

## Agent-count independence

Hooks contain no measurement path (AT-21): `last_success_at` for all
categories was identical before/after ~25 hook invocations across 7
distinct session ids. Observation counts are driven solely by the OS
scheduler and explicit `refresh` — agent count 0/1/5/10/20 cannot
change measurement frequency by construction. A live multi-agent
session was not reproduced; this is the documented substitute.

## Quantitative projection (Issue #35)

Measured rates from the live window above:

- Observations: 20 in ~1.6 h ≈ **12.5/h** across 4 categories
  (dominated by system 300 s + runtime 600 s + connectivity 900 s
  intervals once due; inventory is hourly).
- Samples: 847 rows ≈ **42 samples/observation**.
- DB growth: 528 KiB total after ~1.6 h of scheduler-driven collection
  including WAL checkpointing — call it **≤ ~0.35 MiB/h worst case**,
  and retention (`storage::retention`, db_budget 16 MiB) bounds
  steady-state size regardless of rate.
- Process spawns: scheduler ticks every 4 min → ≤ **360
  `res.exe collect` spawns/day** (was 1,440 at 1-min tick; the tick
  was lengthened after the freshness-bound analysis above, not
  because per-run cost changed), each ~50–90 ms wall (due-check path
  when nothing is due) → **≤ ~30 s CPU-equivalent/day** for the
  no-work path; measurement work adds the per-category collector cost
  (~0.2 s for a full 4-category pass on this machine).
- Queries/hooks are on-demand only: ~50 ms per read, and hook
  invocations inside the 15-min check interval now early-exit before
  the DB open/context build (Issue #39) — per-prompt cost is a state
  file read + config load only.

24 h projection: ≤ ~300 observations/day, ≤ ~13k sample rows/day
pre-retention, DB steady-state bounded well under the 16 MiB budget;
total scheduler CPU ≪ 1 % of one core. These are upper-bound estimates
from measured per-invocation costs — sufficient for the REQ-PERF
budget claim; a literal 24 h soak remains a follow-up, not a blocker.

## Gaps

- No 24 h soak; CPU-time/I-O totals are estimated from per-invocation
  wall times, not OS-level accounting.
- SSH probe volume is 0 in production config (no hosts); probe cost was
  measured only in the sandbox (2 probes, ≤3.1 s each bounded by
  `ConnectTimeout=3` + deadline).
- `sccache`/shared-cache scenarios not applicable to this Rust-only
  single-crate build.
