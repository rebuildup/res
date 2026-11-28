# Configuration and data layout contract

Implements: `REQ-CFG-01`, `REQ-CFG-02`, `REQ-DATA-01`..`REQ-DATA-05`.
Source: `docs/requirements/spec.md` §3.1, §7; input spec §27–28.

## Locations (REQ-DATA-03)

Per-user OS-standard directories; never inside a project directory or Git
worktree:

| OS | Data dir | Config dir |
| --- | --- | --- |
| Windows | `%LOCALAPPDATA%\res` | `%APPDATA%\res` |
| macOS | `~/Library/Application Support/res` | `~/.config/res` |
| Linux / WSL | `$XDG_DATA_HOME/res` (default `~/.local/share/res`) | `$XDG_CONFIG_HOME/res` (default `~/.config/res`) |

`RES_DATA_DIR` / `RES_CONFIG_DIR` environment variables override the
respective directory (tests and advanced use only).

## Data layout (REQ-DATA-04)

```
<data-dir>/
  resources.sqlite3        # canonical observation store (+ -wal/-shm managed by SQLite)
  locks/                   # per-category collector exclusion locks
  ephemeral/               # plugin notification dedup state, TTL-collected
<config-dir>/
  config.toml              # user configuration
```

No per-session state directories are created. `-wal`/`-shm` are managed by
SQLite and never edited directly.

## `config.toml` schema (REQ-CFG-01)

`schema_version = 1` is required and must equal the supported version.
Unknown keys are rejected (`deny_unknown_fields`); invalid values are
reported explicitly, never silently replaced by defaults (REQ-CFG-02).

```toml
schema_version = 1

[identity]                        # generated at install; stable thereafter
device_id = "..."
environment_id = "..."
host_environment_id = "..."

[collection.system]               # interval_seconds / deadline_seconds
enabled = true
interval_seconds = 300
deadline_seconds = 3
# [collection.runtime]    600 / 10
# [collection.inventory]  3600 / 60
# [collection.connectivity] 900 / 10 (per-host deadline)

[storage]
db_budget_mib = 16
total_budget_mib = 32
failsafe_min_free_mib = 64        # = 2 * total_budget_mib (REQ-DATA-16)

[thresholds.disk]                 # warn/crit on available space
warn_free_gib = 20.0
warn_free_pct = 10.0
crit_free_gib = 5.0
crit_free_pct = 2.0

[thresholds.memory]
warn_available_mib = 2048
warn_available_pct = 10.0
crit_available_mib = 512
crit_available_pct = 3.0

[thresholds.cpu]
sustained_pct = 85.0
sustained_observations = 3
max_gap_interval_multiple = 2

[notification]
min_check_interval_minutes = 15
critical_renotify_minutes = 60

[[inventory.roots]]               # explicit scan roots only
path = "~/projects"
label = "projects"

[[ssh.hosts]]                     # explicit hosts only; empty by default
host = "devbox"                   # resolved via existing ssh config
probe_command = "true"
```

Defaults match spec §4.1 periods and §5.1/§3.5 budgets. Collection defaults:
`system` 300s/3s, `runtime` 600s/10s, `inventory` 3600s/60s,
`connectivity` 900s/10s per host.

## Path expansion (REQ-CFG-02)

Configured paths support a leading `~`/`~/` (user home) and `$VAR` /
`${VAR}` environment variables. `%VAR%` is not expanded. Paths are never
interpreted relative to the current working directory unless written as
such by the user; inventory roots should be absolute after expansion.

## Identity (spec §2.4)

`device_id`, `environment_id`, `host_environment_id` are generated at
install time and stored under `[identity]`; they do not change on hostname
changes or CLI updates. Hardware serial numbers and other sensitive
identifiers MUST NOT be used. Windows and its WSL guest are distinct
observation environments; `host_environment_id` correlation is reconciled
by the WSL interop Work Unit.

## Secrets (REQ-CFG-02, REQ-SEC-02)

No passwords, tokens, private keys, or SSH credentials are stored in the
config. SSH authentication relies on the user's existing OpenSSH setup.
