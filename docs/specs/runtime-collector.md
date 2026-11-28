# Runtime Collector contract

Implements: `REQ-RUN-01`..`REQ-RUN-04`, `REQ-CLI-02` (processes/ports/network
options), `REQ-SEC-02` (observation side), `PORT_IN_USE` (diagnostics).
Source: `docs/requirements/spec.md` §4.4, §16 (in doc); review: none specific.
Depends on: `collector.md` (pipeline), `storage.md` (schema v3),
`retention.md` (latest-result tables).

## Scope

One `runtime` observation per run (`scope_key = "local"`), three
independent sections. A section failure degrades that section only;
the batch outcome is `partial` with `error_code=partial_observation`.

| Section | Linux/WSL2 | Windows | macOS |
| --- | --- | --- | --- |
| processes | `/proc/<pid>/{stat,status,exe,cwd}` | Toolhelp32 + `OpenProcess` enrichment | `proc_listallpids` + `proc_pidinfo`/`proc_pid_rusage`/`proc_pidpath` |
| ports | `/proc/net/{tcp,tcp6,udp,udp6}` + inode→pid via `/proc/*/fd` | `GetExtended{Tcp,Udp}Table` OWNER_PID_ALL (v4+v6) | `lsof -nP -iTCP -sTCP:LISTEN` + `-iUDP` (field output) |
| interfaces | `/proc/net/dev` + `/sys/class/net/*/operstate` | `GetIfTable` | `getifaddrs` + `netstat -ibn` counters |

## Processes (REQ-RUN-01)

Stored per `process_snapshot` row: `pid`, `process_started_at` (epoch ms),
`parent_pid`, `process_name` (comm, ≤15 chars), `executable_path`,
`working_directory`, `memory_bytes`, `cpu_time_ms` (cumulative CPU ms),
`cpu_usage` (interval percent — see below).

- No admin rights required. Fields that fail (other users' `exe`/`cwd`
  links, protected processes on Windows) stay `NULL`.
- `cpu_time_ms` is cumulative; `cpu_usage` = interval percent of **one**
  logical processor, computed by `apply_cpu_usage` against the previous
  data observation matched on `(pid, process_started_at)`. PID reuse or
  a missing baseline yields `NULL`, never zero (REQ-DATA-13). Values may
  exceed 100 on multi-threaded processes.
- macOS sources: identity/start from `proc_bsdinfo`
  (`pbi_start_tvsec`/`tvusec`), CPU time from `rusage_info_v4`
  `ri_user_time`+`ri_system_time` (nanoseconds → ms), memory from
  `ri_resident_size`, executable path from `proc_pidpath`.
- Working directory: Linux via `/proc/<pid>/cwd`; Windows and macOS do
  not expose it without private APIs → always `NULL` there.
- Command line and environment are never read (REQ-SEC-02).

## Ports (REQ-RUN-03)

`port_snapshot` rows: `protocol` (`tcp`/`udp`), `local_address`,
`local_port`, `socket_state` (`listen` for TCP LISTEN, `bound` for UDP),
`pid`, `process_started_at`.

- TCP: only state `LISTEN` (0x0A / `MIB_TCP_STATE_LISTEN`). UDP: every
  bound socket row. IPv6 sockets are stored with their v6 address; the
  `protocol` column stays `tcp`/`udp`.
- Owner PID comes from the OS table (Windows), socket-inode→fd walk
  (Linux), or `lsof` on macOS; `process_started_at` disambiguates PID
  reuse. When the owner cannot be resolved the port row is still kept
  with `pid NULL`. macOS `lsof` reports wildcard endpoints as `*`;
  IPv6 endpoints keep their literal address.
- Occupancy is a fact, not a conflict: `PORT_IN_USE` is emitted only by
  `res ports --port <N>` for an explicitly queried port (Info severity).

## Interfaces (REQ-RUN-04)

`interface_snapshot` rows (latest-result table): `ifname`, `link_state`,
`if_kind` (`loopback`/`tunnel`/`physical`|`ethernet`/`virtual`),
`rx_bytes`, `tx_bytes` cumulative counters. Counters are also written as
`network.rx_bytes`/`network.tx_bytes` samples (resource_key = ifname)
for `--since` deltas.

- `res network --since <d>` reports per-interface first→last deltas;
  a counter decrease (reset/reboot/IF re-creation) yields `null`, not a
  negative transfer. Missing observations widen the window honestly via
  `sample_count`/`first_at`/`last_at`.
- Interfaces are **never summed across interfaces** — virtual IFs
  (veth, VPN, WSL mirrors) can double-count the same traffic. Per-IF
  rows only.
- Windows `GetIfTable` counters are 32-bit and may wrap; treat negative
  deltas as resets (same rule).
- Linux `if_kind`: `lo`→loopback; interfaces with a `device` sysfs
  symlink→physical, otherwise virtual (best-effort).
- macOS `if_kind`: `lo`→loopback; `utun*`/`ipsec*`/`gif*`/`stf*`→
  tunnel; `en*`→physical; everything else→virtual. Link state is
  `IFF_UP` from `getifaddrs` (`up`/`down`); byte counters are parsed
  from `netstat -ibn` (interfaces missing from its output keep NULL
  counters — never zero).
- Not collected (MUST NOT): per-process traffic, packet capture,
  bandwidth measurement, payload inspection.

## Read commands

- `res processes [--sort cpu|memory] [--top N] [--pid P]` — latest data
  observation's `process_snapshot`; `--pid` answers the single-process
  query (REQ-RUN-02). Long uptime is reported as `process_age_ms` fact,
  never as an anomaly verdict.
- `res ports [--port N]` — latest `port_snapshot` joined with the same
  observation's processes for owner name/path.
- `res network [--since <d>]` — latest `interface_snapshot` + optional
  counter deltas.

All are pure reads on the query connection (`read-queries.md`).
