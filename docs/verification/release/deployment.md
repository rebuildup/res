# Device deployment status (Issue #40)

Per-device installation and autonomous operation status for the v0.1.0
release candidate (`release-0-1-0`). Scope: CLI binary, OS scheduler
(Collector trigger), and Agent Runtime plugin (hook) on each device.

## Device matrix

| Device | CLI | Scheduler (autonomous collect) | Plugin (auto-notify) | Status |
| --- | --- | --- | --- | --- |
| Windows 11 host `UUU` | `res 0.1.0` via `cargo install --path . --locked` (mise cargo bin) + `target/release/res.exe` used by scheduler wrapper; `inventory.roots` tuned to `~/Desktop` + `~/AppData` with `deadline_seconds=300` (surfaces the 158 GiB WSL vhdx as largest artifact — see `usability-eval.md` S2c) | Task Scheduler `res-collect` → `run-hidden.vbs` → `res.exe collect`, repetition `PT4M` (verified via `Get-ScheduledTask`), `LastTaskResult=0` | Claude Code v2.1.332 `~/.claude/settings.json`: `res hook claude-code` on `SessionStart` + `UserPromptSubmit` | **verified live** |
| WSL2 Ubuntu (`basic@`) | `res 0.1.0` ELF via `cargo install --path /mnt/c/Users/rebui/Desktop/res --locked` → `~/.cargo/bin/res` | systemd user timer `res-collect.timer` (`OnCalendar=*:0/4` after re-setup, `Persistent=true`) → `res-collect.service` oneshot; `systemctl --user list-timers` shows active schedule, last run `status=0/SUCCESS` | none registered (no agent runtime hook inside WSL; Claude Code runs on the Windows host) | **verified live** |
| macOS `mac` (100.83.203.34, arm64, macOS 27.2.1) | `res 0.1.0` via `cargo install --path ~/res --locked` → `~/.cargo/bin/res` | launchd user agent `res-collect` (`StartInterval=240`, plist `~/Library/LaunchAgents/res-collect.plist`), `launchctl kickstart gui/501/res-collect` verified | Claude Code 2.1.330 `~/.claude/settings.json`: `/Users/rebui/.cargo/bin/res hook claude-code` on `SessionStart` + `UserPromptSubmit`; hook JSON output verified on-device | **verified live** |
| Linux (non-WSL) | not installed on a physical device | systemd path implemented and CI-verified (Issue #38) | n/a | CI-verified only — no physical device available |

## Autonomous collection evidence

- Windows: `Get-ScheduledTaskInfo res-collect` → `LastTaskResult: 0`,
  repetition `PT4M`; `res status` shows all four categories `fresh`
  with recent `last_success` timestamps driven by the scheduler.
- WSL: `systemctl --user status res-collect.service` →
  `TriggeredBy: res-collect.timer`, `ExecStart=.../res collect`,
  `status=0/SUCCESS`; timer `NEXT`/`LAST` columns show live firing.

## Agent runtime auto-notification evidence (Claude Code, Windows)

Hook wiring (`~/.claude/settings.json`):

```json
"SessionStart":     [{ "hooks": [{ "type": "command",
  "command": "res hook claude-code", "timeout": 10 }] }],
"UserPromptSubmit": [{ "hooks": [{ "type": "command",
  "command": "res hook claude-code", "timeout": 10 }] }]
```

End-to-end transcript evidence — session
`a9beb101-b141-42ea-bac7-700c45f4366c`
(`~/.claude/projects/C--Users-rebui-Desktop-restro-pv/`):

- Line 4016: `attachment.type=hook_additional_context`,
  `hookEvent=UserPromptSubmit`, content:
  `[Resource Utility] windows x86_64 | disk: C:\ 96% used (19.4 GiB
  free) | mem 14.6 GiB avail | cpu 15% | ssh 0/0 ok` +
  `warning DISK_LOW C:\` finding + `Details: res context |
  Guidance: resource-efficiency`.
- Line 4017: `api-request-blob` — the same payload appears inside the
  outbound API request `message.content` as a `UserPromptSubmit hook
  additional context:` system text block, proving the hook output was
  actually injected into the model context (not merely emitted on
  stdout).

Excerpt preserved at `evidence/hook-additional-context.jsonl`.

Notification semantics verified live during Issue #17 and re-observed:
first check emits summary, repeated `UserPromptSubmit` events inside
the 15-min interval emit nothing (dedup via ephemeral state), and the
DISK_LOW finding produced a real warning notification — matching the
new/rising/resolved/severe-rerun decision rules in
`docs/specs/plugin.md`.

## Update path applied during this convergence

After Issue #39 (`TICK_SECONDS=240` + hook early-exit gate) merged:

- Windows: `target/release/res.exe` rebuilt, `res setup` re-run →
  Task Scheduler repetition confirmed `PT4M`; `cargo install --path .
  --locked` refreshed the PATH binary used by hooks.
- WSL: `cargo install --path /mnt/c/... --locked` rebuilt the Linux
  binary; `res setup` re-run → timer unit regenerated with the new
  cadence (see PR for this issue).

## macOS live evidence

- `res setup` → config `~/.config/res/config.toml`, data
  `~/Library/Application Support/res`, launchd agent `res-collect`
  registered in `gui/501` at 240 s cadence.
- `res collect` → all four categories `executed`; `res doctor` → all
  checks `ok` (cli 0.1.0, sqlite 3.54.1, schema v3, scheduler
  registered, last measurement fresh, storage 0.2 MiB / 32 MiB).
- `res status` → system/runtime/inventory/connectivity all `fresh` /
  `outcome=success`.
- `launchctl kickstart gui/501/res-collect` succeeded; plist shows
  `StartInterval => 240`.

## Honest gaps

- Linux non-WSL has no physical device; systemd path is CI-verified
  only (WSL2 covers the Linux adapter on real hardware).
- macOS agent-runtime coverage: Claude Code hook wired and verified;
  Codex CLI installed but its hook contract is unverified → not wired.
- The hook E2E evidence predates the Issue #39 early-exit gate and the
  Issue #50/#56 footer wording changes; notification semantics are
  covered by unit tests, and installed PATH binaries were refreshed so
  live hooks emit the current footer.
