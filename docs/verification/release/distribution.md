# Distribution, install, update, uninstall (Issue #35)

Verified paths for getting `res` onto a device, keeping it updated,
registering collection, wiring the agent plugin, and removing it.
`res` is a single static Rust binary; there is no installer, daemon,
or service of its own — the OS scheduler is the only persistent
registration.

## CLI binary

| Path | Command | Verified |
| --- | --- | --- |
| Install from source | `cargo install --path . --locked --force` (from a checkout of the release tag/SHA) | Yes — installed to `~/.cargo/bin/res` on this machine; `res --version` → `res 0.1.0` |
| Update | re-run `cargo install --path . --locked --force` after `git pull`; `res doctor` confirms `cli_version` | Yes — same command is the update path; no self-update mechanism exists by design |
| Uninstall binary | remove `res`/`res.exe` from PATH (e.g. `cargo uninstall res`) | Structural — standard cargo behavior; `res` leaves data/config behind intentionally |

Build requirement: Rust toolchain via `mise` (`rust-toolchain.toml`),
`cargo build --release` produces `target/release/res(.exe)` which can
also be copied to any PATH directory manually.

## Data, config, scheduler (`res setup` / `res doctor` / `res uninstall`)

- `res setup` — idempotent: creates `%APPDATA%/res/config.toml`
  (or XDG equivalent), `%LOCALAPPDATA%/res/` data dir, registers the
  `res-collect` OS scheduler entry, records the environment row.
  Re-running changes nothing (`setup-1.txt`/`setup-2.txt`).
- `res doctor` — read-only health report: CLI/SQLite versions, DB
  usability, config validity, scheduler registration, last measurement,
  storage budget, enabled categories.
- `res uninstall` — removes only the scheduler registration; keeps
  data dir and config by default (`--delete-data` exists for full
  removal). Verified: task deleted, DB/config intact, dev workflow
  unaffected (`uninstall.txt`).

Per-OS scheduler backends: Windows Task Scheduler + hidden wscript
wrapper (no console window), WSL systemd user timer with cron
fallback, macOS/Linux structural only (`docs/specs/scheduler.md`).

## Agent plugin (per-runtime, manual adoption)

There is no central plugin registry. Adoption is per device + per
runtime: add a hook entry that runs `res hook <runtime>` with the
runtime's own hook mechanism, after `res` is on PATH and `res setup`
has run once.

Claude Code example (verified on this machine):

```json
"hooks": {
  "SessionStart": [{ "hooks": [{ "type": "command",
    "command": "res hook claude-code", "timeout": 10 }] }],
  "UserPromptSubmit": [{ "hooks": [{ "type": "command",
    "command": "res hook claude-code", "timeout": 10 }] }]
}
```

- `SessionStart` always injects the short environment summary;
  `UserPromptSubmit` is throttled to `notification.min_check_interval_minutes`
  (default 15).
- Fail-open: missing binary/DB/config → exit 0, no output; hook exit
  codes never gate development commands (REQ-PLG-10).
- Removing the hook entries fully disables notifications; `res
  uninstall` is not required for that.

## dotfiles adoption policy

`rebuildup/dotfiles` manages shell/tool config across devices but does
not yet carry `res` entries. Recommended policy (recorded, not yet
implemented — device opt-in is required because a hook pointing at a
missing binary produces shell noise even though `res` itself fails
open):

1. **Binary**: install per device via `cargo install --path
   . --locked --force` from the release tag, or copy
   `target/release/res` onto PATH. dotfiles may document the command
   but should not auto-install on machines without a Rust toolchain.
2. **Config/scheduler**: run `res setup` once per device after install;
   `res doctor` verifies. Config is per-user (`%APPDATA%`/`~/.config`),
   not shared via dotfiles — device-specific `inventory.roots` and
   `ssh.hosts` legitimately differ.
3. **Plugin hooks**: carry the settings.json snippet above in dotfiles
   as an opt-in template; apply only on devices where `res` is
   confirmed installed (`res doctor` green). Machines without `res`
   must not receive the hook entries.
4. **Consistency check performed**: this machine has `res` on PATH
   (cargo-installed), scheduler registered, doctor green, and the
   Claude Code hook entries added — matching the policy above.

## Update/rollback notes

- `res` has no auto-update; upgrading = reinstall binary + `res
  doctor`. Schema migrations are handled inside `res` on open
  (`schema_meta`); rolling back the binary across a schema bump is not
  guaranteed — keep the previous binary only within the same schema
  version.
- `res uninstall` never deletes observations; re-`setup` resumes
  collection against the same DB.
