# P0-01: SQLite concurrent access, WAL, and capacity exhaustion

- Date: 2026-11-29
- Driver: `rusqlite 0.32.1` (bundled SQLite), default features off
- Evidence: `evidence/p0-01-sqlite.jsonl` (Windows 11 host),
  `evidence/p0-01-sqlite-wsl.jsonl` (WSL2 Ubuntu, same crate built in WSL)

## Results

| Question | Result |
| --- | --- |
| WAL mode | `PRAGMA journal_mode=WAL` → `wal` on both Windows and WSL2 |
| Defaults | `synchronous=2` (FULL), `wal_autocheckpoint=1000` pages, page_size 4096 |
| Bulk insert | 2000 rows in one transaction: 7.0 ms (Win) / 0.8 ms (WSL ext4) |
| Interleaved R/W, 500 rounds | 0 read errors both platforms; 1676 ms (Win) vs 11.3 ms (WSL). Single-writer lock serialization is visible on Windows/NTFS but not correctness-relevant |
| Cross-process contention | Parent 300 inserts + child 300 inserts, `busy_timeout=10s`: 0 `SQLITE_BUSY` surfaced, all committed. Win 2044 ms / WSL 3.4 ms |
| Capacity exhaustion | `PRAGMA max_page_count=200` → `SQLITE_FULL` (code `DiskFull`, extended 13) after 198 rows; DB remains readable, `PRAGMA integrity_check` = `ok` |
| Post-full recovery | `PRAGMA max_page_count=0` is **ignored** when below current page count (verified: stays 200). Setting an explicit larger value (100000) restores writes immediately |
| WAL files | `-wal`/`-shm` present after writes as expected |

## Implications for res

- rusqlite + WAL + `busy_timeout` is viable on both Windows and WSL2; no
  alternative driver needed.
- On `SQLITE_FULL` (real disk full or quota), reads continue to work and the
  DB stays consistent; writes fail per-statement. Recovery requires free space
  — no special handling beyond surfacing `DiskFull` distinctly from `Busy`.
- `max_page_count` cannot be used as a "disable limit" reset; any cap
  management must set explicit values ≥ current page count.
- Windows/NTFS write-path latency is ~150x WSL for the same workload
  ( Defender / filesystem filters are the likely cause — not isolated).
  Collection write frequency should be modest on Windows.

## Unverified

- Real disk-full (physical ENOSPC) rather than the page-count proxy.
- Behavior when `-wal` itself cannot grow (checkpoint under full disk).
- Multi-process contention beyond 2 writers.
