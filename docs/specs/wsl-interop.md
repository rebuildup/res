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

When `paths::is_wsl()` is true, `res status` and `res disk` reference
Windows-side stored state on demand:

```
res.exe disk --json        # env override: RES_WINDOWS_EXE
```

- `res.exe` is resolved through the WSL interop PATH; no fixed install
  path is assumed.
- Each interop call has an independent 1000 ms deadline
  (`wsl::HOST_QUERY_TIMEOUT`); the child is killed on expiry.
- The call is a pure read on the Windows side (`disk` opens a query
  connection only) — it never triggers measurement, collection, or
  schema changes (REQ-CLI-01 preserved across the boundary).
- Missing binary, timeout, non-zero exit, or unparseable output →
  `HostCapacity::Unavailable`; the command still exits 0 and reports a
  `HOST_CAPACITY_UNKNOWN` finding (warning) with the reason. WSL-local
  state is unaffected (AT-17).
- Nothing is cached or stored: every read re-references the Windows
  canonical, and the Windows volumes keep their own `observed_at`,
  distinct from WSL-side timestamps (REQ-WSL-04). The WSL collector
  never re-measures host physical resources on a schedule.

## VHDX backing correlation (REQ-WSL-03)

The four capacity notions stay distinct in output:

1. WSL guest filesystem capacity — the local `volumes` section.
2. Virtual disk size limit — not separately measured; not conflated.
3. Host VHDX file size — not measured by `res`; the *location* is what
   matters for correlation.
4. Physical volume free space backing the VHDX — resolved as follows:

   `reg.exe query HKCU\Software\Microsoft\Windows\CurrentVersion\Lxss
   /s` (same 1000 ms deadline) yields per-distro `DistributionName` /
   `BasePath`. The entry matching `WSL_DISTRO_NAME` (or the single
   registered distro) gives the real VHDX base path. Its drive-letter
   prefix is matched against the `mount_point`s reported by
   `res.exe disk --json` — **never** a fixed `C:` assumption. When the
   registry lookup or volume match fails, output states explicitly that
   the backing volume is unknown (`vhdx.correlated = false` +
   `reason`), and `HOST_CAPACITY_UNKNOWN` is emitted.

## Scheduler boundary (REQ-WSL-05)

`res` never starts a stopped WSL instance from the Windows side and
never treats WSL downtime as an error; periods without WSL observations
are simply observation gaps handled by the normal staleness rules.

## Output surface

- `res disk` (WSL only): `data.wsl_host` =
  `{status: "ok"|"unavailable", volumes[], vhdx{base_path,
  backing_mount_point, correlated, reason}}`; human output prints a
  "windows host" section. Non-WSL platforms emit `"wsl_host": null`.
- `res status` (WSL only): adds a `HOST_CAPACITY_UNKNOWN` finding when
  the reference fails or correlation is incomplete.
- `HOST_CAPACITY_UNKNOWN` is produced by the read commands directly —
  it reflects a live interop call, not stored observations, so it is
  not part of `diagnostics::evaluate`.
