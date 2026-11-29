# OS / runtime coverage reconciliation (Issue #35, updated Issue #38/#40)

Maps the actually-verified support surface against the acceptance
criteria. "Verified live" means exercised on the named environment;
"CI-verified" means compiled and unit-tested on that OS via the CI
matrix (`windows-latest`/`ubuntu-latest`/`macos-latest`); "structural"
means the code path exists but was not exercised on that OS.

## Operating systems

| OS | Status | Evidence |
| --- | --- | --- |
| Windows 11 x86_64 | **Verified live** — all collectors, scheduler (Task Scheduler + hidden wscript wrapper), plugin hook, queries | `evidence/` read-*.json, setup/uninstall, hook-sessionstart, ssh-probe |
| WSL2 (Ubuntu, kernel 6.18 WSL2) | **Verified live** — Linux collector path, `res.exe` host reference, VHDX correlation, `HOST_CAPACITY_UNKNOWN` degraded path | `evidence/wsl-*.json` |
| Linux (non-WSL) | **CI-verified** — same `linux.rs` adapters as WSL2 compile and pass all unit tests on `ubuntu-latest`; systemd user-timer path is shared with WSL2 (verified live there). No bare-metal Linux run in this environment | CI run on PR #42, `system::tests::*`, `runtime::tests::*` |
| macOS | **CI-verified** — `darwin.rs` adapters (system: Mach `host_statistics`+sysctl+`mount`/`statvfs`; runtime: libproc+`lsof`+`getifaddrs`/`netstat`; scheduler: launchd) compile and pass unit tests on `macos-latest`. Real-machine launchd registration, `lsof` port mapping, and APFS dedupe are not exercised on real hardware — recorded limit | CI run on PR #42, `system::darwin::tests::*`, `runtime::darwin::tests::*` |

Target environments per spec are macOS / Windows / Linux / WSL2. All
four now have implementation; live verification depth differs per OS
as tabled above — CI verification is real compilation+test evidence,
not a structural claim.

## Agent runtimes (plugin adapters)

| Runtime | Status | Evidence |
| --- | --- | --- |
| Claude Code (`claude-code` adapter) | **Verified end-to-end** — `SessionStart`/`UserPromptSubmit` hooks emit `hookSpecificOutput.additionalContext`; entries in `~/.claude/settings.json`; real session transcript shows `hook_additional_context` attachment injected as system-reminder (session `a9beb101`, 2026-11-28) with dedup/throttle limiting injections | `hook-sessionstart.json`, transcript evidence, live settings.json |
| Other runtimes (Codex, OpenCode, Devin CLI, etc.) | **Unsupported by design** — no adapter is shipped for runtimes whose hook contract was not verified (spec §25); `res hook` rejects unknown runtime names | `plugin.md` runtime table |

Hook failure is fail-open: a missing `res` binary or DB produces exit
0 with no stdout, so runtimes without `res` installed are unaffected.

## Acceptance coverage by environment

All AT-01..AT-32 items verified live were run on Windows 11; WSL2
items are AT-08/AT-17-specific plus shared read paths; CI-verified
OSes (Linux non-WSL, macOS) run the same unit-test suite per OS.
OS-specific live ATs (e.g. launchd registration on real macOS,
bare-metal systemd session) remain unexercised — the adapters are
implemented and CI-verified but real-machine behavior on those OSes
is a documented verification limit, not a coverage claim.

## Gaps carried forward (not release blockers, tracked honestly)

- macOS real-machine run (launchd registration firing, `lsof` port
  owner mapping on a live system, APFS container dedupe on real
  volumes) — adapter is implemented and CI-verified; hardware
  verification pending a macOS device.
- Bare-metal Linux real-machine run — same adapter path as WSL2
  (verified live) plus CI on `ubuntu-latest`; a native systemd user
  session differs only in scheduler plumbing already shared.
- Non-Claude agent runtimes — no verified hook contract; adoption
  requires per-runtime evidence before an adapter is added.
