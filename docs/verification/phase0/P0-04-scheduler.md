# P0-04: Scheduler options for periodic collection

- Date: 2026-11-29
- Evidence: inline command captures

## Results

### Windows

- Task Scheduler service (`Schedule`) is Running; `schtasks /query` works.
- `res` can register a per-user scheduled task (`schtasks /create`) without
  elevation for current-user tasks; system-level tasks need admin.

### WSL2 Ubuntu

- systemd is PID 1 and `systemctl` works; existing user timers observed:
  `pc-setup-converge.timer`, `ci-hygiene.timer`, plus user services
  (`rex.service`, `openclaw-gateway.service`).
- cron + crontab present (`/etc/crontab`, `/etc/cron.d`, `cron.daily`).
- User-level `systemd --user` timers are the established pattern on this
  machine (no sudo needed if lingering is enabled — not verified).

## Implications for res

- Two native mechanisms, one per OS: Windows Task Scheduler (`schtasks`),
  WSL systemd user timer (fallback: cron). res should generate the
  scheduler definition but not silently install it; install is an explicit
  user action.
- Collection cadence should be ≥ the measured per-tick cost budget; see
  P0-07 for the cost model.

## Unverified

- `systemd --user` lingering status for the `basic` user (determines whether
  timers run without an active login session).
- Task Scheduler behavior across sleep/hibernate (missed-run policy).
- Whether res should support macOS launchd (out of current scope; spec pending).
