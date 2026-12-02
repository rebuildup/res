# Lifecycle commands contract

Implements: `REQ-OPS-01` (`setup`), `REQ-OPS-02` (`doctor`),
`REQ-OPS-03` (`uninstall`), `REQ-CLI-01` (doctor's no-side-effects rule).
Source: `docs/requirements/spec.md` §7/§21.3/§29; input doc §29.

## `res setup`

Performs, in order:

1. Creates `<data-dir>` (+ `locks/`, `ephemeral/`) and `<config-dir>`.
2. Config: writes a default `config.toml` (with generated identity IDs)
   when missing; fills missing `identity` fields in an existing file.
   Other user settings are preserved — the file is only rewritten when it
   was created or identity was absent. Invalid config aborts setup with
   an explicit error (REQ-CFG-02).
3. DB initialization: `Db::open_writer` runs schema migrations;
   `collector::register_environment` records the environment row.
4. Scheduler registration via `scheduler::detect()` — idempotent
   (AT-27). An unsupported platform or registration failure is reported
   in the output but does not roll back steps 1–3. When the effective
   HOME resolves under a temporary directory (agent-session scratch
   space), registration is skipped with a warning instead of creating a
   job that would reference paths vanishing with the session
   (`home_temporary` in the JSON report; Issue #128).
5. Prints/returns the installation state: paths, schema version,
   scheduler kind + registration detail, enabled categories.

`--json` emits the same facts inside the standard envelope (`data`
sanitized per REQ-SEC-03).

## `res doctor`

Read-only health report (REQ-OPS-02, REQ-CLI-01): never changes config,
DB, scheduler, or other tools' state, and never starts measurement or
SSH probes. Checks:

| Check | ok | warn | fail | unknown |
| --- | --- | --- | --- | --- |
| `cli_version` | always | | | |
| `sqlite_version` | library version reported | | | |
| `db_usable` | query connection opens, schema version shown | DB file missing | open/migration error | |
| `config` | file parses and validates | file missing (defaults in use) | invalid/unreadable | |
| `scheduler` | registration present and recorded paths match current canonical dirs | not registered; registered but pointing at drifted paths | | unsupported/error; drift check itself failed |
| `last_measurement` | newest `last_success_at` with age | no successful observation | | |
| `measurement_errors` | no failed last outcomes | categories with `failed` outcome listed | | |
| `storage_capacity` | data dir within `total_budget_mib` | over budget | | |
| `enabled_categories` | enabled set listed | | | |

An invalid config is a failed *check*, not a command abort. `doctor`
exits 0 whenever the report itself could be produced; exit codes 1/3/4
are reserved for failures to run the report at all.

## `res uninstall`

1. Removes the `res-collect` scheduler registration (and the generated
   `run-hidden.vbs` wrapper on Windows; systemd unit files on Linux).
   Other tools' and users' registrations are untouched (REQ-OPS-03,
   AT-26, AT-28).
2. Keeps `config.toml` and the data directory by default.
3. `--delete-data` additionally removes the whole data directory (state
   DB, locks, ephemeral state). There is no flag that deletes the config
   file in this Work Unit.

`--json` reports the scheduler result, kept/removed paths.
