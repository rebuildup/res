# OS / runtime coverage reconciliation (Issue #35)

Maps the actually-verified support surface against the acceptance
criteria. "Verified" means exercised live on the named environment
during Phase 6 (`acceptance-tests.md`); "structural" means the code
path exists and is unit-tested but was not run on that OS.

## Operating systems

| OS | Status | Evidence |
| --- | --- | --- |
| Windows 11 x86_64 | **Verified live** — all collectors, scheduler (Task Scheduler + hidden wscript wrapper), plugin hook, queries | `evidence/` read-*.json, setup/uninstall, hook-sessionstart, ssh-probe |
| WSL2 (Ubuntu, kernel 6.18 WSL2) | **Verified live** — Linux collector path, `res.exe` host reference, VHDX correlation, `HOST_CAPACITY_UNKNOWN` degraded path | `evidence/wsl-*.json` |
| Linux (non-WSL) | Structural — `src/system/linux.rs`, `src/runtime/linux.rs` unit-tested; no bare-metal Linux run in this environment | `system::tests::*`, `runtime::tests::*` |
| macOS | Structural only — no macOS adapter claims; scheduler registration is documented as structural in `docs/specs/scheduler.md` | — |

Initial release target per spec §4 is Windows 11 / WSL2; other OSes
are explicitly out of the verified envelope, not claimed.

## Agent runtimes (plugin adapters)

| Runtime | Status | Evidence |
| --- | --- | --- |
| Claude Code (`claude-code` adapter) | **Contract verified + wired on this machine** — `SessionStart`/`UserPromptSubmit` hooks emit `hookSpecificOutput.additionalContext`; entries added to `~/.claude/settings.json` (backup `.bak-res`); end-to-end delivery occurs on next interactive session | `hook-sessionstart.json`, live settings.json |
| Other runtimes (Codex, OpenCode, Devin CLI, etc.) | **Unsupported by design** — no adapter is shipped for runtimes whose hook contract was not verified (spec §25); `res hook` rejects unknown runtime names | `plugin.md` runtime table |

Hook failure is fail-open: a missing `res` binary or DB produces exit
0 with no stdout, so runtimes without `res` installed are unaffected.

## Acceptance coverage by environment

All AT-01..AT-32 items verified live were run on Windows 11; WSL2
items are AT-08/AT-17-specific plus shared read paths. ATs that are
OS-agnostic by construction (storage atomicity, dedup, GC, budgets)
are covered by unit tests plus the Windows live run. No AT is claimed
for macOS or bare-metal Linux.

## Gaps carried forward (not release blockers, tracked honestly)

- Bare-metal Linux / macOS real-machine runs — outside initial target.
- Non-Claude agent runtimes — no verified hook contract; adoption
  requires per-runtime evidence before an adapter is added.
- Claude Code end-to-end hook delivery on this machine is configured
  but its first real session injection was not observable inside this
  CLI session; the emitted payload contract itself was verified
  directly (`hook-sessionstart.json`).
