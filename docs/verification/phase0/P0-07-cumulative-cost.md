# P0-07: Cumulative execution cost model

- Date: 2026-11-29
- Evidence: synthesized from P0-01/02/03/06 measurements

## Per-operation measured costs (this machine)

| Operation | Cost |
| --- | --- |
| sysinfo refresh (cpu_all + memory) | ~0.4 ms |
| sysinfo + disk list refresh | ~0.5 ms |
| SQLite batch insert 2000 rows (txn) | 0.8 ms (WSL) / 7.0 ms (Win) |
| SQLite single-row insert under cross-process contention | ~7 ms avg (Win, incl. lock waits) / ~0.01 ms (WSL) |
| Storage scan 43k files / 7.3 GB (warm) | ~720 ms |
| Spawn `wsl.exe` | ~200 ms |
| Spawn PowerShell `Get-Counter`/`Get-CimInstance`/`typeperf` | ~1.2–1.9 s |

## Cost model for a collection tick

A plausible tick = refresh OS metrics + append samples to SQLite (+optional
storage scan on a slower cadence).

- Metrics + SQLite append per tick: **~1–10 ms** — negligible even at
  1 Hz on Windows, sub-ms-class on WSL.
- Adding a full storage scan per tick: +~0.7 s warm — acceptable at ≥60 s
  cadence, wasteful at 1 Hz. Scan cadence must be decoupled from metric
  cadence.
- Any design that spawns PowerShell/typeperf/wsl.exe per metric per tick
  costs **seconds per tick** — rejected by measurement.
- Process spawn for the collector itself is once per schedule, not per
  sample; a resident collector amortizes further.

## Implications for res

- Target architecture: single long-lived or per-tick `res` process doing
  in-process metric reads (sysinfo or PDH) + SQLite WAL append.
- Storage scanning is a separate, slower job (scheduler-driven), not part of
  the metric loop.
- Cross-OS (host↔WSL) collection must batch behind one interop call or a
  resident helper; per-metric `wsl.exe` spawns are too slow.

## Unverified

- Cost under disk pressure / AV scanning on Windows.
- Idle vs loaded CPU effect on refresh latency.
- SQLite write amplification over long uptimes (WAL checkpoint cadence).
