# P0-02: OS-specific measurement means

- Date: 2026-11-29
- Host: Windows 11 (10 logical CPUs visible to sysinfo: 20), 32 GiB RAM;
  WSL2 Ubuntu, 8 vCPUs, ~24 GiB allocated
- Evidence: `evidence/p0-02-sysinfo-win.jsonl`,
  `evidence/p0-02-sysinfo-wsl.jsonl`,
  `evidence/p0-02-counter-cost-win.jsonl`, plus inline command captures below

## Windows

| Means | Measured cost | Notes |
| --- | --- | --- |
| `sysinfo 0.38.4` in-process refresh (cpu_all + memory) | ~315–490 µs/sample | Works; CPU% needs ≥1 interval between refreshes (we used 200 ms) |
| Spawn `powershell Get-Counter` per sample | ~1864 ms | Infeasible per-sample |
| Spawn `powershell Get-Counter` (2nd run) | ~1628 ms | consistent |
| `typeperf -sc 1` per sample | ~1718 ms | same class |
| `Get-CimInstance Win32_Processor` | ~1207 ms | same class |
| `wsl.exe -d Ubuntu -- true` | ~198 ms | per-invocation floor |
| `wsl.exe ... cat /proc/loadavg` | ~233 ms | procfs read itself is cheap; spawn dominates |

PDH counters themselves are available (`Get-Counter -ListSet` enumerates
sets); the cost is process spawn, not the API. An in-process PDH binding
(`windows` crate) or `sysinfo` avoids it. `sysinfo` was verified working for
CPU/memory/disk aggregates; per-process and per-disk IO counters were not
yet exercised.

## WSL2 Ubuntu

- `sysinfo` in-process refresh: ~350–510 µs/sample (cpu_all + memory),
  8 vCPUs reported.
- procfs available: `/proc/stat`, `/proc/meminfo`, `/proc/diskstats`
  (ram* + sda/sdb/sdc/sdd devices), `/proc/pressure/{cpu,memory,io}` (PSI).
- systemd is PID 1 (`systemctl is-system-running` = `running`); cron and
  systemd user timers both available.
- WSL disk view reports the virtual disk (5.3 TB total) — device-level
  attribution needs care (sdd = 1 TB VHDX likely backing store).

## Implications for res

- Per-sample process spawning (PowerShell/typeperf/wsl.exe) is 3–4 orders of
  magnitude too slow for routine collection. Metric reads must be in-process:
  `sysinfo` (verified) or direct PDH/`windows`-crate bindings for Windows,
  procfs/sysinfo for Linux/WSL.
- WSL-side collection via a persistent helper avoids the ~200 ms `wsl.exe`
  spawn per sample; a one-shot `wsl` invocation per collection tick is only
  viable at ≥1 minute cadence, or via a resident collector.
- WSL2 memory/disk numbers describe the VM, not the Windows host; res must
  label the measurement domain explicitly (host vs WSL guest).

## Unverified

- GPU metrics (not probed; likely needs vendor APIs).
- Network interface counters via sysinfo on this host.
- PDH-specific counters beyond what sysinfo exposes (e.g., per-process IO).
