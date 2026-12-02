# Windows/WSL interop contract

Scope: REQ-WSL-01..05 (spec §4.7), diagnostic `HOST_CAPACITY_UNKNOWN`
(REQ-DIA-03), acceptance `AT-17`.

## Canonical separation (REQ-WSL-01)

Windows and WSL are distinct observation environments with separate
SQLite databases by construction: `paths::resolve_dirs` yields
`%LOCALAPPDATA%\res` on Windows and `$XDG_DATA_HOME/res` (or
`~/.local/share/res`) under WSL. Neither side ever opens the other's
WAL database; there is no shared-file access path.

## Host reference via `res.exe` (REQ-WSL-02)

Fetching Windows-side state happens **on the collection side**, never
on the read path (Issue #102):

- The WSL `system` collector calls `wsl::query_host_capacity()`, which
  invokes `res.exe disk --json` (env override: `RES_WINDOWS_EXE`;
  resolved through the WSL interop PATH — no fixed install path) and
  `reg.exe query ... Lxss /s` for VHDX placement.
- Windows tool resolution (`res.exe`, `reg.exe`, `where.exe`) does not
  depend on a single PATH snapshot (Issue #122). Candidates are tried in
  order: explicit env override → PATH entries → well-known
  `/mnt/<drive>/Windows/System32` (drive discovered, not assumed) →
  `where.exe` on the Windows PATH, with `C:\...` results converted to
  drvfs form. A candidate that spawns is authoritative; fallbacks exist
  only for spawn-level resolution failures.
- Each interop call has its own bounded deadline
  (`wsl::HOST_COLLECT_TIMEOUT`, 20 s); the child is killed on expiry.
  This budget is independent of the system measurement deadline
  (`deadline_seconds`), which is evaluated before the fetch — per
  REQ-PERF-01 the WSL→Windows exe launch is measured separately from
  local collection.
- The Windows-side call is a pure read (`disk` opens a query
  connection only) — it never triggers measurement, collection, or
  schema changes (REQ-CLI-01 preserved across the boundary).
- The result is stored in the single-row `wsl_host_state` table
  (schema v4) inside the same observation commit: `status`
  (`ok`/`unavailable`), `reason`, `volumes_json`, `vhdx_json`, and
  `fetched_at` (the WSL-side collection time).

**Read commands never spawn processes or wait on connections.** `res
status`, `res disk`, `res context`, and agent hooks replay the stored
row only:

- stored `ok` → `data.wsl_host.status = "ok"` with the stored volumes
  and VHDX correlation, plus `fetched_at`/`freshness`;
- stored `unavailable`, never-collected, or stale (older than the
  system stale boundary) → local data returns immediately and a
  `HOST_CAPACITY_UNKNOWN` finding (warning) carries the stored reason;
  the command still exits 0 (AT-17).

## VHDX backing correlation (REQ-WSL-03)

The four capacity notions stay distinct in output:

1. WSL guest filesystem capacity — the local `volumes` section.
2. Virtual disk size limit — not separately measured; not conflated.
3. Host VHDX file size — not measured by `res`; the *location* is what
   matters for correlation.
4. Physical volume free space backing the VHDX — resolved during
   collection as follows:

   `reg.exe query HKCU\Software\Microsoft\Windows\CurrentVersion\Lxss
   /s` (same collection deadline) yields per-distro `DistributionName` /
   `BasePath`. The entry matching `WSL_DISTRO_NAME` (or the single
   registered distro) gives the real VHDX base path. Its drive-letter
   prefix is matched against the `mount_point`s reported by
   `res.exe disk --json` — **never** a fixed `C:` assumption. When the
   registry lookup or volume match fails, the stored `vhdx` block
   records `correlated = false` + `reason`, and read commands emit
   `HOST_CAPACITY_UNKNOWN`.

## Scheduler boundary (REQ-WSL-05)

`res` never starts a stopped WSL instance from the Windows side and
never treats WSL downtime as an error; periods without WSL observations
are simply observation gaps handled by the normal staleness rules.

## Output surface

- `res disk` (WSL only): `data.wsl_host` =
  `{status: "ok"|"unavailable"|"not_applicable", source: "collection",
  volumes[], vhdx{base_path, backing_mount_point, correlated, reason},
  fetched_at, freshness, reason?}`; human output prints a
  "windows host" section. Non-WSL platforms emit `"wsl_host": null`.
- `res status` / `res context` (WSL only): add a
  `HOST_CAPACITY_UNKNOWN` finding when the stored state is unavailable,
  never collected, stale, or correlation is incomplete.
- `HOST_CAPACITY_UNKNOWN` is produced by the read commands directly
  from stored state — it is not part of `diagnostics::evaluate`.
