# P0-05: Existing agent runtimes' hook capabilities

- Date: 2026-11-29
- Evidence: live configuration inspection on this machine (no secrets read)

## Results

| Runtime | Hook mechanism observed | Events seen |
| --- | --- | --- |
| Claude Code | `~/.claude/settings.json` → `hooks` map, `type: command`, `matcher`, `timeout` | `SessionStart` (with `^(startup|resume|clear|compact|fork)$` matcher), `PostToolUse`, others in file |
| Codex CLI | `~/.codex/hooks.json` + `[features] hooks = true` in `config.toml`, per-hook `trusted_hash` state | `PostToolUse` (matcher `Bash`), `SessionStart`, `pre_tool_use` plugin hooks |
| OpenCode | `~/.config/opencode/plugins/*.js` JS plugins + `opencode.json` permissions | plugin-based (herdr-agent-state.js observed) |
| Devin CLI | project `.devin/` config supports hooks (documented in devin-cli docs) | user-prompt-submit / tool hooks per docs |

All four runtimes can execute a local command on lifecycle/tool events, so
`res` can be invoked as a hook (e.g., session start, post-tool) or run as an
independent collector — runtime modification is not required for a
measurement-only tool.

## Implications for res

- Hook integration, if the spec wants it, is a thin adapter per runtime:
  read event JSON on stdin, emit metrics/decision on stdout/exit code.
  skill-graph's `src/hook.rs` + `src/adapter.rs` (Claude Code / Codex /
  OpenCode adapters, plugin packaging under `plugins/`) is the reference
  implementation to reuse patterns from — not code to depend on.
- Keep res runtime-agnostic at core: hooks are adapters, collection is
  shared.

## Unverified

- Exact hook event payload schemas per runtime version (needs per-runtime
  doc check at implementation time).
- Whether Devin CLI hooks can block vs only observe.
