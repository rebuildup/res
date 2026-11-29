# Release verification (Issue #19)

Phase 6 comprehensive evaluation for `res` v0.1.0 on the release
candidate (`release-0-1-0`). Scope per spec §10–§12 and Issue #19.

## Environment

- Host: Windows 11 (x86_64), hostname `UUU`
- WSL2: Ubuntu (kernel 6.18.58.1-microsoft-standard-WSL2), `res`
  installed via `cargo install --path . --locked` (cargo 1.100.0)
- Binary: `target/release/res.exe` built from the release branch HEAD
- Scheduler: Windows Task Scheduler task `res-collect` (every 4 min,
  hidden via `run-hidden.vbs`/`wscript`)
- Observation DB: `%LOCALAPPDATA%/res/resources.sqlite3`, schema v3

## Method

- Unit/integration coverage: `cargo test` (77 tests) — each AT maps to
  named tests where live reproduction was impractical.
- Live checks: release binary against the real scheduled environment,
  plus isolated `RES_DATA_DIR`/`RES_CONFIG_DIR` sandboxes for probes
  that must not touch production state.
- Evidence: raw command outputs under `evidence/`.

## Status summary

| Class | ATs |
| --- | --- |
| Verified live on this machine | AT-01, AT-02, AT-03, AT-08, AT-13, AT-15, AT-17, AT-18, AT-19, AT-21, AT-22, AT-26, AT-27, AT-31(partial), AT-32 |
| Verified by unit tests (live reproduction impractical in session) | AT-04, AT-05, AT-06, AT-07, AT-09, AT-10, AT-12, AT-23, AT-24, AT-25(supported by live scan), AT-28 |
| Partial / deferred | AT-11, AT-14, AT-16, AT-20, AT-29, AT-30 |

Honest gaps are listed per-AT in `acceptance-tests.md`; nothing
unverified is claimed as passed.

## Documents

- `acceptance-tests.md` — AT-01..AT-32 + supplementary items
- `cumulative-cost.md` — REQ-PERF-02 soak/cost measurements (AT-30)
- `practicality-eval.md` — spec §12 A–E evaluation and 9 success
  conditions
- `coverage.md` — OS × agent-runtime support reconciliation (Issue #35)
- `distribution.md` — install/update/uninstall/plugin/dotfiles paths
- `skill-eval.md` — AT-29 structural + real-use evaluation of
  resource-efficiency at pinned aude-skills SHA + formal distribution
  path
- `deployment.md` — per-device CLI/Collector/Plugin installation and
  autonomous operation status (Issue #40)
- `usability-eval.md` — end-to-end observe→notify→act evaluation with
  real agent runtime tasks (control vs notification arms)
- `evidence/` — raw outputs referenced above
