# Connectivity Collector contract

Scope: REQ-CON-01..07 (spec §4.6), diagnostics `SSH_UNREACHABLE` /
`SSH_AUTH_FAILED` (REQ-DIA-03), read command `res ssh` (REQ-CLI-05).

## Targets (REQ-CON-01)

Only hosts explicitly listed under `[[ssh.hosts]]` in `config.toml` are
probed. `~/.ssh/config` and `ssh -G` output are never enumerated or used
to discover targets; the default configuration has an empty host list,
which is a valid empty state (one `local`-scope success batch with
`connectivity.hosts.configured = 0`).

Each host produces one `ObservationBatch` per run with
`scope_key = target_key = <host alias>` and one `connectivity` row
(`probe_kind = "ssh_exec"`). Duplicate aliases in config collapse to the
first entry.

## Probe (REQ-CON-02/03/04)

The probe spawns the user's existing `ssh` binary with an argument
array — no shell, no string concatenation:

```
ssh -n -T -o BatchMode=yes -o ConnectTimeout=3 -o ConnectionAttempts=1
    -o StrictHostKeyChecking=yes -o ClearAllForwardings=yes
    -o PermitLocalCommand=no <host> <probe_command>
```

`probe_command` defaults to `true` and must be non-empty (config
validation rejects empty values). stdin/stdout are `/dev/null`; only
stderr is captured for classification. OpenSSH client configuration
(`~/.ssh/config`, keys, agents, multiplexing) is inherited unchanged —
`res` implements no authentication logic (REQ-CON-02, REQ-SEC-02) and
stores no credentials.

`ConnectTimeout` does not bound the whole exchange (proxy commands,
auth, remote command), so the Collector enforces its own deadline:
the child is polled and killed at `min(now + deadline_seconds,
ctx.deadline)`. For connectivity, `collection.connectivity
.deadline_seconds` is a **per-host** budget (default 10s) and the
framework scales the run deadline by the number of configured hosts.

## Status classification (REQ-CON-05)

`connectivity.status` takes exactly one of:

`reachable`, `timeout`, `connection_refused`, `dns_failure`,
`authentication_failed`, `host_key_error`, `proxy_failure`,
`remote_command_failed`, `unknown_failure`, `not_checked`.

OpenSSH stderr is a heuristic, not a stable contract. Classification
order:

1. Known ssh-level signatures (case-insensitive substring):
   host-key (`host key verification failed`,
   `remote host identification has changed`) → `host_key_error`;
   `permission denied (` → `authentication_failed`; DNS resolution
   failures → `dns_failure`; `connection refused` →
   `connection_refused`; `proxycommand`/`proxy command` →
   `proxy_failure`; `connection timed out`/`operation timed out` →
   `timeout`.
2. Collector deadline kill → `timeout`.
3. Exit 0 → `reachable`.
4. Exit 255 (ssh's own failure exit) with no recognized signature →
   `unknown_failure`.
5. Any other non-zero exit → `remote_command_failed` (ssh propagates
   the remote command's exit status).
6. Anything else (signal, spawn-side anomaly) → `unknown_failure`.

`ssh` spawn failure (binary missing) marks the batch `failed` with
`error_code = ssh_spawn_failed: ...` — an environment problem, not host
data.

## Backoff (REQ-CON-06)

State lives on the connectivity row: `consecutive_failures` and
`next_probe_at`.

- `reachable` → `consecutive_failures = 0`, next probe at the normal
  category interval (default 15 min).
- First failure → next probe in 30 min; second and later failures → 60
  min.
- `authentication_failed` / `host_key_error` → 24 h backoff
  (`BACKOFF_CREDENTIAL_MS`): a config change or explicit re-check is
  preferred over retrying, so repeated probes do not feed the target's
  auth log or security tooling.

On scheduled runs, a host whose stored `next_probe_at` is still in the
future is not probed; the batch records `status = not_checked` with the
preserved `consecutive_failures`/`next_probe_at`. `res refresh
connectivity` (manual trigger) always probes — it is the explicit
re-check path. `not_checked` rows never feed diagnostics; SSH findings
use the latest real probe status per target
(`latest_connectivity_statuses`).

## Semantics boundary (REQ-CON-07)

A `reachable` result means only that the SSH session and probe command
completed. It says nothing about remote disk, memory, or processes, and
`res` never reads or syncs a remote `res` database. Remote internal
state is out of scope for this collector.

## Read path

`res ssh [--host <alias>] [--json]` is a pure read (REQ-CLI-01): it
shows each configured host's latest probe row (status, duration,
consecutive failures, `next_probe_at`, freshness). `--host` matches the
configured alias exactly. Diagnostics: `SSH_UNREACHABLE` (warning) for
failure statuses, `SSH_AUTH_FAILED` (warning) for
`authentication_failed`/`host_key_error`.
