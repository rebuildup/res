# System Collector contract

Implements: `REQ-SYS-01`..`REQ-SYS-04`, `REQ-COL-02` (read path),
`REQ-PERF-01` (system deadline budget). Source: `docs/requirements/spec.md`
§4.1, §4.3, §15 (input doc); review dispositions R5 (WSL boundary), R9.

## Scope

One `system`-category observation per run covering CPU, memory, and local
storage volumes. Runs only via `res collect`/`res refresh` — read commands
never trigger it.

## Platform adapters (`src/system/`)

| Platform | CPU | Memory | Volumes |
| --- | --- | --- | --- |
| Windows | `GetSystemTimes` cumulative counters | `GlobalMemoryStatusEx` | `GetLogicalDrives` + `DRIVE_FIXED` filter + `GetVolumeInformationW`/`GetDiskFreeSpaceExW` |
| Linux/WSL2 | `/proc/stat` aggregate | `/proc/meminfo` (+ `/proc/pressure/memory` PSI `some avg10` when present) | `/proc/mounts` + `statvfs`, local FS whitelist |
| macOS | `host_statistics(HOST_CPU_LOAD_INFO)` ticks (user+system+idle+nice) | `hw.memsize`/`vm.swapusage`/`kern.memorystatus_level` sysctls + `HOST_VM_INFO` page counts | `mount` enumeration + `statvfs`, local FS whitelist |
| other | reported unavailable | reported unavailable | reported unavailable |

Unavailable metrics are stored as NULL samples — never zero
(REQ-DATA-13). A fully failed probe returns `ObserveError` so the
framework records a `failed` observation.

### Volume selection (REQ-SYS-01)

- Windows: `DRIVE_FIXED` only. Removable/network drives are excluded.
- Linux/WSL2: filesystem-type whitelist (`ext*`, `xfs`, `btrfs`, `f2fs`,
  `zfs`, `vfat`, `msdos`, `ntfs*`, `exfat`). `tmpfs`/`overlay`/`drvfs`/`9p`/
  `squashfs` and other pseudo or interop filesystems are excluded — WSL
  does not re-collect Windows host drives (REQ-WSL-04). One entry per
  backing device (bind mounts share capacity). Mounts flagged `ro`
  (read-only, e.g. the WSL2 kernel-headers image) are excluded: their
  capacity is fixed by design and not actionable (Issue #47).
- macOS: whitelist `apfs`, `hfs`, `ufs`, `msdos`, `exfat`, `ntfs`;
  `devfs`/`autofs`/`smbfs`/`nfs` and other pseudo or network
  filesystems excluded. Mounts flagged `read-only`/`rdonly` (sealed
  system volume, disk images) are likewise excluded. APFS volumes in
  one container share capacity, so entries are deduplicated by
  container device (`disk3s1s1`/`disk3s5` → `disk3`); one entry per
  container.
- Per-volume `statvfs` failure is recorded in `volume_errors` and makes
  the batch `partial`, not failed.

### CPU (REQ-SYS-02)

Cumulative counters are stored as `cpu.counter.total`/`cpu.counter.idle`
samples (unit `ticks`; platform-dependent tick size — only deltas are
meaningful). `cpu.usage_pct` is computed at collect time from the
previous committed counters read back via a query connection. No
previous counters or a counter reset → `cpu.usage_pct` is NULL
(unavailable), never 0. No sleeping or long waits.

Other CPU samples: `cpu.logical_count`, `cpu.load_1m/5m/15m`
(`/proc/loadavg` on Linux; `getloadavg` on macOS; NULL on Windows).
macOS counters are Mach cpu ticks — units differ per platform but only
deltas are meaningful, matching the Linux/Windows contract.

### Memory (REQ-SYS-03)

`memory.total_bytes`, `memory.available_bytes`, `memory.swap_total_bytes`,
`memory.swap_available_bytes`, `memory.used_pct` (derived),
`memory.pressure_avg10`, and `memory.reclaimable_bytes` (Linux only:
`Buffers` + (`Cached` − `Shmem`) + `SReclaimable` from `/proc/meminfo`;
`Shmem` is subtracted because tmpfs/shared memory is live data that
`drop_caches` does not release; absent on Windows/macOS). Semantics of `available` differ per OS and are
documented per adapter; Windows swap figures are the page-file
remainder, an approximation. macOS `available` = (free + inactive +
speculative) pages × page size — an approximation since macOS exposes
no single "available" figure; `pressure_avg10` carries
`kern.memorystatus_level` (percent, higher = more headroom) instead of
Linux PSI.

### Storage samples

Per volume (`resource_key` = mount point): `storage.total_bytes`,
`storage.available_bytes`, `storage.used_bytes`. Descriptive fields
(mount point, fs type, volume id) persist in `volume_snapshot`
(schema v2) because `samples` cannot hold strings.

### WSL→Windows host reference (Issue #102, REQ-WSL-02/03/04)

On WSL only, `observe_system` additionally fetches the Windows-side
stored state via `wsl::query_host_capacity()` (`res.exe disk --json` +
`reg.exe` Lxss lookup, `wsl::HOST_COLLECT_TIMEOUT` = 20 s per call —
independent of the 3 s measurement deadline, which is evaluated before
the fetch). The result is stored in the single-row `wsl_host_state`
table inside the same commit; read commands (`res status`, `res disk`,
`res context`, hooks) replay it and never spawn processes or wait on
interop. Contract details: `docs/specs/wsl-interop.md`.

## Outcome

`success` when all sections probed cleanly; `partial` when any section
failed, any volume failed, the deadline was hit, or no volumes were
found. Deadline overrun downgrades `success` → `partial`
(`error_code=deadline_exceeded`).

## Retention

All system samples are numeric timeseries → 7-day retention per
REQ-DATA-14 (enforced by the retention Work Unit, Issue #10).
