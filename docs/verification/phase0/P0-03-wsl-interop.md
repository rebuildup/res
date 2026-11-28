# P0-03: Windows/WSL interop boundaries

- Date: 2026-11-29
- Evidence: inline command captures (no dedicated probe)

## Results

- Windows executables run inside WSL2 via binfmt interop:
  `/mnt/c/.../res-probes.exe counter-cost 1` executed successfully
  (total wall ~1.78 s, dominated by the probe's inner PowerShell spawn).
- `wsl.exe` from Windows: ~198 ms for `true`, ~233 ms including a procfs read.
- WSL2 has systemd as PID 1; `wsl -d Ubuntu -- <cmd>` works non-interactively.
- WSL user is `basic`; repo checkouts live on `/mnt/c` (slow path) — the
  pc-setup convention keeps dev trees on the Linux filesystem (`~/src`).

## Implications for res

- A single `res` binary can serve both sides if it detects its runtime
  (Windows native vs WSL guest) and reads the appropriate metric source —
  `sysinfo` already abstracts both.
- Cross-boundary collection (Windows host metrics from inside WSL or vice
  versa) requires either interop calls (~200 ms floor per `wsl.exe` spawn)
  or a resident helper on the far side. Treat cross-OS collection as a
  separate, opt-in mode — not part of the per-tick hot path.
- Paths must be handled per-side (`C:\...` vs `/mnt/c/...`); do not assume a
  shared filesystem view for state (SQLite DB location differs per side).

## Unverified

- `wsl --exec`/`wsl -e` vs default shell startup variance across distros.
- Interop when `appendWindowsPath`/`interop` is disabled (not the case here).
- Latency under concurrent WSL invocations.
