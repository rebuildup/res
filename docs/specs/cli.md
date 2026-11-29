# CLI contract

Implements: `REQ-CLI-01`..`REQ-CLI-06`, `REQ-SEC-03` (output side).
Source: `docs/requirements/spec.md` §5.2, §9.2; review dispositions R6, R8.

## Command surface

Public commands (clap, `src/cli.rs`):

`status`, `disk`, `cpu`, `memory`, `processes`, `ports`, `network`, `ssh`,
`context`, `refresh`, `doctor`, `setup`, `uninstall`, plus the internal
`collect` entry point invoked by OS schedulers and the internal `hook`
entry point invoked by agent-runtime hook configurations
(`plugin.md`).

There is no generic `inspect` command; each command maps to a concrete
question. Internal query/render/arg handling is shared across commands.

## Global and per-command options

- `--json` (global): machine-readable output on stdout. No decoration,
  progress, or ANSI color is mixed into JSON output.
- `--since <duration>`: on time-series commands (`disk`, `cpu`, `memory`,
  `network`). Duration syntax: `<n>s|m|h|d`, compounds allowed (`1h30m`).
- `disk --top <N>` (inventory entries per root, default 10),
  `disk --volume <name>` (also filters inventory root keys);
  `processes --sort cpu|memory`,
  `processes --top <N>`, `processes --pid <N>`; `ports --port <N>`;
  `ssh --host <alias>`.
- `refresh [system|runtime|inventory|connectivity|all]`: defaults to
  `system`. `--force` does not exist.
- `--help` on every command (clap-provided).

## Read purity (REQ-CLI-01)

Read commands (`status`/`disk`/`cpu`/`memory`/`processes`/`ports`/`network`/
`ssh`/`context`) MUST NOT start measurement, SSH probes, filesystem scans,
process termination, DB schema changes, config changes, or scheduler
changes. `doctor` performs lightweight direct checks of installation state
only; it does not run detailed measurement or SSH probes.

## Exit codes (REQ-CLI-04)

| Code | Meaning |
| --- | --- |
| 0 | Success (including `refresh` result reuse) |
| 1 | Runtime error |
| 2 | Invalid arguments (clap parse errors use this code) |
| 3 | Target data or configuration does not exist |
| 4 | Database unusable or corrupt |
| 5 | Observation processing failed or partially failed |

A `warning`/`critical` resource state is not a query failure. Diagnostics go
to stderr for runtime errors; normal output goes to stdout.

## JSON envelope (REQ-CLI-06, R6)

Every `--json` response uses the common envelope:

```json
{
  "schema_version": 1,
  "environment": {
    "device_id": "...", "environment_id": "...",
    "host_environment_id": "...", "hostname": "...",
    "platform": "windows|macos|linux|wsl", "architecture": "..."
  },
  "generated_at": "<RFC3339 UTC>",
  "data": { },
  "findings": [ ],
  "issues": [ ]
}
```

- `schema_version` is a public contract; breaking changes bump it.
- `data` carries command-specific payloads; each observation reports
  metric/resource_key/value/unit/observed_at/availability/freshness/quality.
- `findings` carries diagnostic results (contract finalized in the
  diagnostics Work Unit).
- `res refresh --json` includes per-category `action`:
  `executed` | `reused_fresh` | `skipped_in_progress` | `failed` (R6).
- SQLite internal tables are not a public API; external tools reading the DB
  directly get no compatibility guarantee.

## Output sanitization (REQ-SEC-03)

Externally-sourced strings (paths, process names, SSH errors, filenames)
pass through `sanitize_field` before reaching human or agent output:
ANSI escape sequences are stripped; `\n`/`\r`/`\t` collapse to a space;
remaining control characters are removed. Data and instructions stay
distinguishable in agent-facing output.
