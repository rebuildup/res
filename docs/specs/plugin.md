# Agent Plugin hook contract

Implements: `REQ-PLG-01..10`, `REQ-PRN-04`, `REQ-SEC-02` (notification
minimization half).
Source: `docs/requirements/spec.md` §6/§26, review finding R7.

`res hook <runtime>` is the runtime-facing entry point an agent runtime
invokes from its own hook configuration. It is **not** a measurement
path: it only reads stored observations (the same data as `res
context`) and emits a bounded context-injection payload on stdout.
The hook never blocks or gates the runtime's own commands
(REQ-PLG-10).

## Invocation

```text
res hook claude-code    # SessionStart/UserPromptSubmit-style hooks
res hook codex          # Codex hooks (same hookSpecificOutput contract)
res hook plain          # plain-text stdout fallback / testing
```

stdin carries the runtime's hook payload as JSON. Only two fields are
read, best-effort: `hook_event_name` and `session_id`. Malformed or
empty stdin is treated as a non-session check for session `default`.

Exit code is always 0. Any internal failure (missing config, unreadable
DB, serialization error) prints at most a one-line diagnostic to stderr
and produces no stdout. Hook exit codes are never used to gate
development commands.

## Supported runtimes

An adapter exists only for runtimes whose hook event and
context-injection contract has been verified against the real product
(spec §25 — no fictional adapters).

| Adapter | Events consumed | Output contract |
| --- | --- | --- |
| `claude-code` | `SessionStart`, `UserPromptSubmit`, other hook events | `{"hookSpecificOutput":{"hookEventName":<event>,"additionalContext":<text>}}` on stdout |
| `codex` | `SessionStart`, `UserPromptSubmit` (Codex bundled plugin hooks) | identical to `claude-code` — Codex accepts the same `hookSpecificOutput`/`additionalContext` shape |
| `plain` | any | the rendered text on stdout |

`SessionStart` events always inject the short environment summary and
bypass the minimum check interval. Other events are subject to
`notification.min_check_interval_minutes` (default 15, floor 1).

## Data source (REQ-PLG-09)

The hook builds its view through `commands::build_context` — the same
pure-read path as `res context`. It never runs collectors, probes SSH,
scans the filesystem, or writes to the observation DB. All externally
sourced strings pass through `sanitize_field`; notification text
contains observed facts and suggested read commands only
(`res context`), never action commands.

## Notification decision (REQ-PLG-07)

Per session (`session_id`, falling back to `default`), notify when:

- first check for the session → short environment summary
  (`SessionStart`-style, REQ-PLG-03);
- a new important finding appears (severity ≥ warning);
- an already-notified finding's severity increases;
- a previously notified important finding resolves;
- stored state is unreadable / DB missing → one `unavailable`
  notification, never a normal "all ok" (REQ-PLG-05);
- a critical finding persists past
  `notification.critical_renotify_minutes` (default 60).

Info-severity findings never trigger a notification alone. Unchanged
content is not repeated: identical rendered text is suppressed via a
content hash.

## Notification budget (REQ-PLG-08)

Byte caps on UTF-8 output (token counts are model-dependent; bytes are
the enforceable bound):

| Kind | Cap |
| --- | --- |
| Session summary, no findings | 512 B |
| Normal alert | 1024 B |
| Critical findings present | 2048 B |

Rendering shows at most 4 important findings, truncates long
messages/targets, keeps paths identifiable via their last two
components, appends `… +N more (res context)`, and always ends with an
actionable footer naming the read command that best matches the
notified finding kinds (`res disk` for `DISK_*`/`LARGE_*`, `res ssh`
for `SSH_*`, `res ports` for `PORT_*`, `res memory` for `MEMORY_*`,
`res cpu` for `CPU_*`, otherwise `res context`):
`Details: run … for live data | Guidance: resource-efficiency`.
`fit_budget` drops trailing lines before
truncating the header.

## Dedup state and GC (REQ-PLG-06, R7)

State is per-session, stored at
`<data-dir>/ephemeral/plugin-state-<session>.json` (session ids are
sanitized to `[A-Za-z0-9_-]`). Allowed fields only: last check time,
last notified finding codes+severity, content hash, last critical
renotify time, unavailable flag. No agent registry, no execution
management, no task history, no persistent agent DB.

On every state write, `gc_ephemeral` removes files in the ephemeral
directory older than 24 h (TTL per R7). GC is best-effort and never
blocks notification.

A gate sentinel (`ephemeral/res-plugin-gate`) is touched on every hook
invocation; optional runtime-side gate scripts may use its mtime to
avoid spawning `res` more often than the configured check interval,
bounding cumulative hook cost (REQ-PLG-09).

## Fail-open (REQ-PLG-10)

Every failure path — missing binary state, corrupt state file, DB
locked or absent, invalid config, serialization error — resolves to
exit 0 with empty stdout. The hook is a context *enhancement*; the
development workflow must work identically with the plugin absent,
failing, or the CLI uninstalled.

## Configuration

`notification.min_check_interval_minutes` and
`notification.critical_renotify_minutes` in `config.toml`
(`docs/specs/configuration.md`). Missing config falls back to defaults
so a fresh machine still gets a working hook.

## Plugin package distribution

The repository ships an Agent Plugins 1.0.0 package at `plugins/res/`
(`plugin.json` + `skills/` + `hooks/hooks.json`). The package contains
no observation or diagnostic logic — bundled hooks only invoke `res
hook` on `PATH`, and the `res` skill only documents CLI usage. The CLI
(`cargo install device-resource-utility`) is a prerequisite; runtimes
fail open when it is absent.

### Marketplaces

- `.claude-plugin/marketplace.json` (repo root): Claude Code marketplace.
  Codex also reads this file as a legacy-compatible marketplace.
- `.agents/plugins/marketplace.json`: Codex marketplace.

Install paths:

```text
# Claude Code
claude plugin marketplace add rebuildup/res
claude plugin install res@rebuildup        # or /plugin install res@rebuildup

# Codex
codex plugin marketplace add rebuildup/res
codex plugin add res@rebuildup             # hooks require one-time trust review in /hooks

# OpenCode (git package with subdirectory selector)
opencode plugin add 'github:rebuildup/res#main::path:plugins/opencode'

# pi (git package; repo-root package.json carries the pi manifest)
pi install git:github.com/rebuildup/res
```

### Runtime adapters outside the Agent Plugin package

- `plugins/opencode/` — OpenCode server plugin (`@opencode/plugin`).
  On the session `context` hook it spawns `res hook plain` and appends
  the text to `event.system`. Fails open on missing binary, timeout
  (5 s), or any error.
- `plugins/pi/res-extension.ts` — pi extension. On `before_agent_start`
  (user-message runs only) it spawns `res hook plain` and returns the
  text as a session `message`. Fails open identically.
- Root `package.json` exposes the pi manifest (`pi.extensions`,
  `pi.skills` pointing at `plugins/res/skills`) so `pi install` from
  git resolves both the extension and the skill.

### Cursor

`plugins/res/plugin.json` follows the Agent Plugins standard that
Cursor consumes. Cursor-specific distribution is via the Cursor
Marketplace (application/submission flow documented at
docs.cursor.com); no Cursor-only adapter is shipped because the
standard package is the portable surface.

### Official marketplace submissions

- Claude Code: submit the plugin to Anthropic's directory per
  https://code.claude.com/docs/en/plugins/publish (marketplace entry
  already validates via `claude plugin validate`).
- Codex: plugins are discovered through marketplace repositories; the
  `.agents/plugins/marketplace.json` entry is the submission surface.
- Cursor: apply through the Cursor Marketplace program.
- OpenCode / pi: no central official marketplace gate; git-sourced
  packages are the canonical install path (pi additionally lists
  `pi-package`-keyworded npm packages in its gallery — publishing the
  root package to npm is a future option once an npm release process
  exists).
