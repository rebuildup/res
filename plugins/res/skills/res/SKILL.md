---
name: res
description: Use when assessing device resource usage, disk pressure, CPU or memory load, listening ports, SSH host reachability, or deciding whether stored observations are fresh enough to act on. `res` provides already-collected observations so the agent does not need to re-scan the device manually.
---

# res — Device Resource Utility

`res` is a local-first CLI that periodically measures device resources and stores the results. This skill covers how to use its stored observations and when to run live commands.

## Preconditions

- The `res` binary must be on `PATH` (install: `cargo install device-resource-utility`, or the platform package from the res repository releases).
- Observations are collected by an OS scheduler registered via `res setup`. If `res status` reports stale or missing categories, run `res doctor` and `res setup` before trusting the data.

## Stored observations vs live commands

- `res context` — compact summary of current findings and freshness. Cheapest first stop.
- `res status` — overall status plus per-category freshness.
- `res disk|cpu|memory|processes|ports|network|ssh` — category detail from stored observations.
- `res refresh <category>` — explicitly trigger a new observation when stored data is too stale for the task.
- `res doctor` — installation and observation health check.

Prefer stored observations: they are collected on a schedule and include freshness metadata. Do not run broad manual scans (full-disk walks, `du`/`Get-ChildItem -Recurse` over whole volumes) when a `res` category already answers the question — that is the duplicate work this tool exists to prevent.

## Acting on findings

- Disk pressure: `res disk` shows volumes and the largest known artifacts. Clean only what the evidence identifies; confirm before deleting user data.
- CPU/memory: `res processes --sort cpu|memory --top N` identifies the top consumers before changing anything.
- Ports/SSH: `res ports` and `res ssh` answer reachability questions without probing hosts manually.
- Resource cleanup decisions should preserve user work, builds needed for the current task, and reproducibility — reduce waste, not capability.
