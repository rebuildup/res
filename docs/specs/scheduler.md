# Scheduler contract

Implements: `REQ-COL-01` (OS-scheduled entry point), `REQ-COL-07`
(OS-native scheduling, no resident service), `REQ-OPS-01`/`REQ-OPS-03`
(registration lifecycle), review R8 (no console window on Windows).
Source: `docs/requirements/spec.md` §4.2/§7/§29; input doc §29;
P0-04 scheduler evidence; P0-08 R8 console-window probe.

## Model

One OS-level registration per user runs `res collect` on a fixed cadence.
`collect` with no category argument evaluates every enabled category's
`next_due_at` and only measures what is due, so the scheduler tick can be
frequent without violating per-category intervals (REQ-COL-07). No
resident service, daemon, or agent is required (REQ-COL-01, AT-01).

The tick period is `TICK_SECONDS = 240` (4 minutes) on every platform.
It is bounded below by freshness, not by category intervals: the
shortest interval is 300s and data goes stale at 2x interval (600s),
so the worst-case gap `interval + tick + run` must stay under 600s —
240s leaves ~59s of margin. Longer ticks would trade measurement
freshness for fewer no-op process spawns; the chosen value keeps the
freshness contract intact while cutting scheduler spawns from
1440/day to 360/day (Issue #39).

Registration name is `res-collect` everywhere. Registration is
idempotent: `setup` may run any number of times and leaves exactly one
registration (AT-27). `uninstall` removes only this registration — never
other tasks, timers, or user settings (REQ-OPS-03).

## Windows: Task Scheduler

- Registered via `schtasks /create /tn res-collect /tr <action>
  /sc minute /mo 4 /f` as the current user — no elevation, no stored
  credentials. `/f` makes re-registration idempotent. (`/mo` derives
  from `TICK_SECONDS`.)
- **Console window (R8/REQ-OPS-01):** P0-08 confirmed a console-subsystem
  exe launched by an interactive task gets a console allocated, and S4U
  registration was denied (0x80070005) on a non-elevated account. The
  chosen mechanism is therefore a windowless host: `setup` generates
  `<data-dir>/run-hidden.vbs` which resolves `res` via PATH at run
  time (a `res --version` probe, which also detects shims whose
  versioned target is gone) and falls back to the exe captured at setup,
  then runs it window-hidden via `Wscript.Shell.Run ... , 0, True`.
  The task runs `wscript.exe //nologo //B <vbs>`. Window style `0`
  gives the child no console; `res` itself stays a console-subsystem
  binary so interactive CLI use is unchanged. PATH resolution keeps
  the registration valid across install-method and version changes
  (e.g. mise upgrades); `where` distinguishes "not on PATH" from a
  failed run so the fallback only fires when PATH has no `res`.
- Headless safety: `main` calls `ensure_std_handles()` on Windows; when
  std handles are missing/invalid (no console), they are pointed at `NUL`
  so `println!`/`eprintln!` cannot panic inside scheduled runs
  (REQ-SEC-04).
- `is_registered`: `schtasks /query /tn res-collect` exit status.
- `unregister`: `schtasks /delete /tn res-collect /f` plus removal of
  the generated `run-hidden.vbs`.

## Linux / WSL: systemd user timer

- Units written to `$XDG_CONFIG_HOME/systemd/user/` (default
  `~/.config/systemd/user/`): `res-collect.service` (Type=oneshot) and
  `res-collect.timer` (`OnCalendar=*:0/4`, `Persistent=true`,
  `WantedBy=timers.target`). The calendar step derives from
  `TICK_SECONDS`.
- `ExecStart` points at a generated launcher script
  `<data-dir>/res-collect.sh` (mode 0755) rather than the executable
  itself. The script snapshots the interactive PATH at setup, prefers
  `res` resolved via PATH at run time, and falls back to the exe seen
  by `res setup` — so registrations survive install-method and version
  changes (mise upgrades, `cargo install` updates) without re-running
  setup. Service managers hand processes a minimal PATH, which is why
  the snapshot is embedded in the script. Under WSL the snapshot is
  additionally augmented with the discovered `/mnt/<drive>/Windows/
  System32` directories so Windows interop tools stay resolvable even
  when `appendWindowsPath` is disabled (Issue #122). Because a mise-style
  PATH can place a *versioned* install dir (`installs/<tool>/<version>`)
  ahead of shim dirs, the script probes PATH entries whose basename is
  `shims` for an executable `res` before falling back to plain PATH
  resolution — otherwise scheduled collection would stay pinned to the
  version active at setup time after `mise upgrade` (Issue #135).
- Register: write units → `systemctl --user daemon-reload` →
  `systemctl --user enable --now res-collect.timer`.
- Availability is probed via `systemctl --user show-environment`. WSL (or
  any Linux) without a working systemd user session reports the scheduler
  as unavailable — support is never assumed (spec §29, P0-04 lingering
  caveat). `Persistent=true` catches up one missed run after downtime.
- `is_registered`: `systemctl --user is-enabled res-collect.timer`.
- `unregister`: `disable --now` the timer, remove both unit files and
  the launcher script, `daemon-reload`.

## macOS: launchd user agent

- A per-user LaunchAgent plist is written to
  `~/Library/LaunchAgents/res-collect.plist` with `Label=res-collect`,
  `ProgramArguments=[<data-dir>/res-collect.sh]` — the same generated
  launcher script used by systemd (PATH snapshot + PATH-first
  resolution + exe fallback), so the registration survives install
  and version changes. `StartInterval=240`, `RunAtLoad=false`, and
  stdout/stderr appended to `<data-dir>/scheduler.log`. `PATH` is
  pinned to the standard macOS locations plus Homebrew prefixes so
  `ssh`/`lsof`/`netstat` resolve.
- Register: `launchctl bootout gui/<uid>/res-collect` (best-effort,
  idempotency) → `launchctl bootstrap gui/<uid> <plist>`; on older
  macOS without `bootstrap`, falls back to `launchctl load -w`.
  `gui/<uid>` targets the logged-in user's session — no daemon, no
  elevation (REQ-COL-01/07).
- `is_registered`: `launchctl print gui/<uid>/res-collect` exit status.
- Drift check (`registration_drift`, Issue #128): the `path =` line of
  `launchctl print` is compared with the canonical plist path;
  a mismatch means the job was registered from a different (e.g.
  temporary) HOME and is reported by `res doctor`. The Windows task
  gets the same check via the wrapper path in `schtasks /xml`.
  systemd needs none — units are discovered by directory, not by a
  stored registering path.
- `unregister`: `launchctl bootout` plus removal of the plist file and
  the launcher script.
- Agents run only while the user is logged in; collection gaps during
  logout are recorded as missing observations, matching the
  no-resident-service boundary.

## Failure isolation (REQ-SEC-04)

Scheduler registration/unregistration failures are reported to the user
and never block `setup`'s local initialization or `doctor`'s checks.
Collection runs are already isolated per category by the collector
framework (`collector.md`); a crashed scheduled run leaves the previous
snapshot readable.
