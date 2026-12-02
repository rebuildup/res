# res — Device Resource Utility plugin

Agent plugin package for [res](https://github.com/rebuildup/res), a
local-first CLI that periodically measures device resources (disk, CPU,
memory, ports, SSH reachability) into a local SQLite store and answers
questions through read-only commands.

This package contains no observation or diagnostic logic of its own:

- `hooks/hooks.json` invokes `res hook claude-code` on `SessionStart`
  and `UserPromptSubmit`, injecting stored resource findings as bounded
  additional context.
- `skills/res/SKILL.md` teaches the agent when and how to query stored
  observations (`res context`, `res status`, `res doctor`, …) instead of
  re-scanning the device manually.

## Prerequisites

- The `res` binary must be on `PATH`
  (`cargo install device-resource-utility`, or a platform package from
  the res repository releases).
- Observations are collected by an OS scheduler registered via
  `res setup`. Without it, hooks fail open and inject nothing.

## Install

```text
# Claude Code
claude plugin marketplace add rebuildup/res
claude plugin install res@res

# Codex
codex plugin marketplace add rebuildup/res
codex plugin add res@res
```

The package follows Agent Plugins 1.0.0; the same manifest is consumed
by runtimes that support the standard. Fail-open is contractual: a
missing or broken `res` binary never blocks the agent session.
