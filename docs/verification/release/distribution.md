# Distribution, install, update, uninstall (Issue #35)

Verified paths for getting `res` onto a device, keeping it updated,
registering collection, wiring the agent plugin, and removing it.
`res` is a single static Rust binary; there is no installer, daemon,
or service of its own — the OS scheduler is the only persistent
registration.

## CLI binary

| Path | Command | Verified |
| --- | --- | --- |
| Install from crates.io | `cargo install device-resource-utility` | Yes — `cargo install` from the registry installs `res 0.1.1` (verified 2026-11-29) |
| Install via pc-setup/mise (standard device path) | `"cargo:device-resource-utility"` in `mise.global.toml` → `mise install` | Yes — pc-setup PR #270; applied on Windows/WSL2/macOS, `res 0.1.1` via mise shims |
| Install from source | `cargo install --path . --locked --force` (from a checkout of the release tag/SHA; development only) | Yes — installed to `~/.cargo/bin/res` on this machine; `res --version` → `res 0.1.0` |
| Install from GitHub Release binary | download `res-<target>` archive from the release page, extract, place `res` on PATH | Workflow added (`release.yml`); first binary-bearing release pending next tag |
| Update | `cargo install device-resource-utility --force` (crates.io) or re-run the source/binary path; `res doctor` confirms `cli_version` | Yes — same command is the update path; no self-update mechanism exists by design |
| Uninstall binary | `cargo uninstall device-resource-utility` (or remove `res`/`res.exe` from PATH manually) | Structural — standard cargo behavior; `res` leaves data/config behind intentionally |

### crates.io package verification (Issue #67)

- Package name: `device-resource-utility` (`res` is taken on crates.io).
  `[lib] name = "res"` / `[[bin]] name = "res"` keep the crate and CLI
  names unchanged.
- `cargo package` → 47 files, 502 KiB (119 KiB compressed): `src/`,
  `Cargo.toml`, `Cargo.lock`, `README.md`, `LICENSE` only — dev files
  excluded via `exclude`.
- `cargo publish --dry-run` → package verified and upload simulated
  successfully (aborted by dry-run as expected).
- Installed the packaged crate locally (`cargo install --path
  target/package/device-resource-utility-0.1.0 --force`) → `res 0.1.0`
  on PATH; `res doctor` all checks ok; `res hook plain` emits the
  expected notification payload. The packaged CLI alone supports
  setup/doctor/Collector/Plugin.
- Published to crates.io as `device-resource-utility v0.1.1`
  (2026-11-29). Verified end-to-end: `cargo install
  device-resource-utility` from the registry installs `res 0.1.1`.
- v0.1.1 GitHub Release carries prebuilt binaries for windows-msvc,
  linux-gnu, macOS aarch64/x86_64 + SHA256 (release.yml; the first run's
  release job lacked a checkout and was completed manually from the same
  artifacts — workflow fixed in c424281).

Build requirement: Rust toolchain via `mise` (`rust-toolchain.toml`),
MSRV `rust-version = "1.89"`, `cargo build --release` produces
`target/release/res(.exe)` which can also be copied to any PATH
directory manually.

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

1. **Binary**: install per device via `cargo install
   device-resource-utility` (crates.io, once published) or from a GitHub
   Release binary archive; `cargo install --path . --locked --force`
   from the release tag remains the development/fallback path. dotfiles
   may document the command but should not auto-install on machines
   without a Rust toolchain or before the crates.io package exists.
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
  doctor`. **Scheduler path stability (Issue #71, fixed)**: scheduled
  jobs no longer depend on the versioned exe path. Windows Task
  Scheduler runs a generated VBS that resolves `res` via PATH
  (a `res --version` probe) with the setup-time exe as fallback; systemd/launchd
  run `<data-dir>/res-collect.sh`, which snapshots the interactive
  PATH, prefers PATH-resolved `res`, and falls back to the setup-time
  exe. `mise upgrade`, `cargo install` updates, and old-version
  directory removal therefore keep autonomous observation working
  without re-running `res setup` (re-running `setup` refreshes the
  PATH snapshot and fallback exe). Requires one `res setup` re-run on
  devices registered before this change. Schema migrations are handled inside `res` on open
  (`schema_meta`); rolling back the binary across a schema bump is not
  guaranteed — keep the previous binary only within the same schema
  version.
- `res uninstall` never deletes observations; re-`setup` resumes
  collection against the same DB.

## Agent Plugin distribution (Issue #74, verified 2026-11-29)

Plugin package lives at `plugins/res/` (Agent Plugins 1.0.0) with
marketplaces at `.claude-plugin/marketplace.json` and
`.agents/plugins/marketplace.json`. Verified on this machine:

- `claude plugin validate ./plugins/res` and `claude plugin validate .`
  → both pass (README install line added per validator advice).
- `claude plugin marketplace add <repo>` + `claude plugin install
  res@rebuildup` → installed (scope: user); `claude plugin details res`
  shows Skills(1) res + Hooks(2) SessionStart/UserPromptSubmit. The two
  pre-existing manual `res hook claude-code` entries in
  `~/.claude/settings.json` were removed — plugin is now the single
  provider (no duplicate injection).
- `codex plugin marketplace add <repo>` → marketplace `rebuildup`
  registered; `codex plugin add res@rebuildup` → installed+enabled,
  cache contains `plugin.json`, `hooks/hooks.json`, `skills/res/SKILL.md`.
  First Codex session requires one-time hook trust review (`/hooks`).
- OpenCode: `"plugins": ["<abs path>/plugins/opencode"]` in global
  `opencode.json` → `opencode plugin list`/server log shows
  `loading plugin .../plugins/opencode/index.ts` with no errors; a real
  `opencode run` session produced `plugin-state-ses_*.json` with
  `content_hash` set — the hook emitted and the text was pushed into
  `event.system`.
- pi: `pi install <repo>` (local path; `git:github.com/rebuildup/res`
  is the post-merge path) → `pi -p` session produced
  `plugin-state-<uuid>.json` with `content_hash` set — the extension's
  `before_agent_start` handler ran `res hook plain` and injected the
  notification as a session message.
- `res hook codex` emits the identical `hookSpecificOutput` JSON as
  `claude-code` (verified against Codex hooks reference; same stdin
  fields `hook_event_name`/`session_id`).

Known gaps: Claude Code agent-turn verification is blocked by expired
OAuth on this machine (hook delivery path itself was verified on
macOS); Codex agent-turn is quota-limited until 11/30 — install and
hook-materialization are verified, first-run trust review pending.
Cursor has no local CLI for verification; the package follows the
Agent Plugins standard Cursor consumes — marketplace submission is a
follow-up.
