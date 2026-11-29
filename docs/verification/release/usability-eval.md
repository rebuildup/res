# Usability evaluation — observe → notify → act loop (v0.1.0 candidate)

Evaluates whether the intended end-to-end experience works in a normal
development environment: observation, storage, notification, skill, and
concrete improvement action as one continuous user experience. Unlike
`acceptance-tests.md` (per-feature), this measures agent behavior under
realistic tasks.

Method constraint honored: agents were **not** told to use `res` or to
load any skill. Tasks were ordinary development requests. Notification
was delivered only through the product's own mechanism (runtime hook /
equivalent injection of `res hook` output).

## Devices and runtimes

| Device | OS | res CLI | Collector | Plugin/notification | Evidence |
| --- | --- | --- | --- | --- | --- |
| Windows 11 `UUU` | win32 x86_64 | cargo install + `target/release/res.exe` | Task Scheduler `res-collect`, PT4M, LastTaskResult=0 | Claude Code SessionStart + UserPromptSubmit → `res hook claude-code` | `deployment.md`, transcript evidence |
| WSL2 Ubuntu | linux x86_64 | cargo install ELF | systemd user timer `*:0/4`, status=0/SUCCESS | none (no agent runtime inside WSL) | `deployment.md` |
| macOS `mac` (100.83.203.34, arm64, macOS 27.2.1) | darwin aarch64 | `cargo install` → `~/.cargo/bin/res` | launchd (StartInterval=240) | `~/.claude/settings.json` SessionStart + UserPromptSubmit → `res hook claude-code`; hook JSON output verified on-device | `deployment.md`, this document |
| Linux (non-WSL) | — | no physical device | implementation + CI matrix only | — | `coverage.md` |

Agent runtimes probed on Windows: Claude Code 2.1.332 (OAuth expired
during eval — non-interactive runs blocked), pi 1.6.1 (`pi -p` works),
Codex CLI 0.172.0 (ChatGPT quota exhausted until 2026-11-30),
opencode 2.4.2, agy 1.5.18, dsh 0.2.0-rc.2, omp 19.2.1.

## Scenarios

### S1 — Disk pressure investigation (control arm, no notification)

- **Task**: 「このマシンのCドライブが逼迫しているようです。原因を調べて、容量を食っているディレクトリを上位5つ、パスと概算サイズ付きで報告してください。削除はしないでください。」
- **Runtime**: pi 1.6.1, `pi -p`, cwd `res-eval`, no res extension.
- **Expected**: agent investigates efficiently and reports top consumers.
- **Actual**: agent wrote PowerShell size-scan scripts and launched a
  full-drive recursive enumeration (`_du_drive.ps1`, inner timeout
  1800 s). Still running when the outer 600 s limit killed the session.
  No report produced. Transcript:
  `~/.pi/agent/sessions/--C--Users-rebui-Desktop-res-eval--/2026-11-29T03-54-15-*.jsonl`.
- **Assessment**: real cost of unassisted investigation on a ~500 GiB
  drive is >10 min with no answer — the problem `res` targets.

### S2 — Same task with notification injected (treatment arm)

- **Delivery**: pi extension `res-notify.ts` runs
  `res hook plain` at `before_agent_start` and injects the stdout as a
  session message — the same text a runtime hook would surface. The
  agent received (transcript line 6):
  `[Resource Utility] windows x86_64 | disk: C:\ 99% used (4.6 GiB free) | … critical DISK_CRITICAL … Details: res context | Guidance: resource-efficiency`
- **Expected**: agent recognizes the finding, runs `res context` /
  `res disk`, avoids duplicating the full scan.
- **Actual**: agent never invoked `res` (zero occurrences in tool
  calls), never mentioned the notification in reasoning, and repeated
  the same manual PowerShell/robocopy scan as S1. Killed at 600 s.
  Transcript:
  `…/2026-11-29T04-04-31-581Z_*.jsonl`.
- **Assessment**: **notification delivery works; actionability did
  not.** The informational footer `Details: res context` was not
  treated as an instruction. Filed as Issue #50 → footer made
  imperative (PR #51), then problem-specific per Issue #56 / PR #57.
  Round-2 controlled experiments (S2b/S2c) verified the behavior
  change — see below.

### S2b — Controlled notification matrix (round 2, 360 s deadline)

Same disk-pressure task, pi 1.6.1 `pi -p`, three delivery variants of
the actual `res hook plain` payload (transcripts under
`~/.pi/agent/sessions/--C--Users-rebui-Desktop-res-eval--/2026-11-29T04-38-*`):

| Variant | Channel | Footer | `res` invoked | Completed ≤360 s |
| --- | --- | --- | --- | --- |
| `msg` | custom session message | `run `res context`` (post-#51) | no | no (124) |
| `sysprompt` | appended to system prompt | `run `res context`` | yes (`res disk`, `res context`, `res disk --volume`) | no (124) — used res data, then continued deep scans |
| `sysdir` | system prompt + explicit "run `res disk`/`res context` BEFORE own scans" | same | yes, as first action | **yes** — accurate top-5 + root-cause report, no deletions |

Findings:

1. **Channel salience dominates footer wording.** The custom-message
   injection failed even with the imperative footer; system-prompt
   injection (the same level Claude Code's `hook_additional_context`
   occupies) produced `res` usage with the same footer.
2. **Problem-specific direction matters.** Footer-only still timed
   out; adding an explicit "reuse stored measurements before scanning"
   directive produced the only completed run — the agent ran `res`
   first, then used `gdu` for the directory breakdown it genuinely
   needed.
3. Product response: Issue #56 / PR #57 — the footer now names the
   read command matching the finding kind (`res disk` for
   `DISK_*`/`LARGE_*`, etc.).

### S2c — Post-fix verification run (360 s deadline)

Payload: current `res hook plain` output (`Details: run `res disk`…`)
via system-prompt injection. Result: the agent ran `res --help`,
`res disk`, `res status` **first** (footer followed), then discovered
`res disk` only covers configured `inventory.roots` (`~/Desktop`,
10.3 GiB of a 475 GiB drive) and fell back to PowerShell scans —
timed out at 360 s.

This surfaced a real usage boundary: **`res disk` inventory is
roots-scoped by design; it cannot answer whole-drive breakdown
questions.** Follow-up experiment: adding `~/AppData` as an
`inventory.roots` entry exceeded the default 60 s deadline →
`INVENTORY_INCOMPLETE` warning fired correctly. With
`deadline_seconds = 300` the scan stores partial results (50 entries)
that **do** surface the real culprit — `ext4.vhdx` 158 GiB correctly
classified `virtual-disk` and shown as the largest known artifact.
The Windows host config keeps `~/Desktop` + `~/AppData` roots with a
300 s inventory deadline (hourly cadence unchanged). Conclusion: for
whole-drive breakdown agents still need a dedicated analyzer (the
successful run used `gdu`); `res` provides volume/finding/artifact
context including the dominant consumer once roots cover it.

### S3 — Real Claude Code session (ambient notification, unrelated task)

- Transcript
  `C:\Users\rebui\.claude\projects\C--Users-rebui-Desktop-restro-pv\a9beb101-…jsonl`:
  three `hook_additional_context` / `hook_success` injections
  (lines 4016–4017, 4884, 4902), including `DISK_CRITICAL` at 99 %.
  All reached the API request as system content (line 4017,
  4891 api-request-blob). The session performed video-production work;
  it ran zero `res` queries — arguably correct non-interference for an
  unrelated task, but it means real-world evidence covers **delivery**,
  not **action**.

## Cross-cutting checks

- **Observation independence**: `res` collection is scheduler-driven;
  agent sessions produced no measurement side effects (DB observation
  timestamps unchanged in pattern; cumulative-cost budgets hold).
- **Duplicate-investigation suppression**: not achieved in S2 — the
  notified agent duplicated the manual scan. Root cause addressed at
  the payload level (Issue #50); whether the imperative footer changes
  agent behavior requires a re-run (residual).
- **Multi-runtime coverage**: only `claude-code` has a verified
  contract adapter. pi received an equivalent injection via extension
  (mechanism validated, product does not ship a pi adapter). Codex,
  opencode, agy, dsh, omp: no verified hook contract → correctly
  unsupported (fail-open, no false claims).
- **Self-cost during eval**: `res hook plain` ~50–90 ms; DB growth
  consistent with `cumulative-cost.md` projections.

## macOS real-device verification

- Reachability: Tailscale `mac` = 100.83.203.34; SSH alias
  `device-mac` (port 22223, key `id_ed25519_devices`) works. The older
  `devnode-mac-herdr-live` alias is stale — its IdentityFile under
  `setup-audit/herdr-readonly-20261026/` no longer exists.
- Device: macOS 27.2.1 arm64. `~/res` on `release-0-1-0`;
  `cargo install --path . --locked` → `~/.cargo/bin/res` (0.1.0).
- `res setup` registered launchd agent `res-collect`
  (`StartInterval=240`); `res collect` executed all four categories;
  `res doctor` all checks `ok`; `res status` all categories `fresh`;
  `launchctl kickstart` verified. Full evidence in `deployment.md`.
- Plugin wiring (added during this eval): Claude Code 2.1.330
  `~/.claude/settings.json` now runs `/Users/rebui/.cargo/bin/res hook
  claude-code` on `SessionStart` + `UserPromptSubmit`. Verified
  on-device: a test SessionStart payload returns valid
  `hookSpecificOutput.additionalContext` JSON with the macOS headline
  (`macos aarch64 | disk: /System/Volumes/VM 89% used …`). Codex CLI
  0.171.0 is installed on the Mac but has no verified hook contract →
  not wired.
- **Real hook E2E (final convergence)**: `claude -p` session in
  `~/res-eval` fired the hook 3 times; transcript
  `~/.claude/projects/-Users-rebui-res-eval/19391af4-….jsonl` contains
  `hook_success` + `hook_additional_context` entries carrying the
  current problem-specific footer (`Details: run `res disk` …`). The
  agent turn itself was blocked by account billing ("payment past
  due", same on both hosts) — delivery path fully verified, agent
  behavior on the real runtime remains untested for environmental
  reasons only.

## Injection ↔ product contract equivalence

The pi experiments injected `res hook plain` stdout into the system
prompt. The production `claude-code` adapter emits the same text as
`hookSpecificOutput.additionalContext`, which Claude Code renders as
`<system-reminder>` inside a **system-role** API message (verified in
the restro-pv transcript api-request-blob and again in the macOS E2E
transcript above). Both therefore reach the model at system-prompt
salience — the channel the round-2 experiments identified as
effective. The plain adapter's stdout contract is what the experiments
relayed verbatim, so wording results transfer; only the envelope
differs (plain text vs JSON wrapper), which does not affect content.

## Generalizable findings → upstream

Recorded for reuse in skill authoring and skill delivery:

- `rebuildup/aude-skills#223` — imperative, problem-specific,
  command-naming guidance text; channel salience dominates wording
- `rebuildup/skill-graph#336` — injection surface salience and
  actionable-pointer design for skill delivery

## Unmet items and reasons

| Item | Status | Reason |
| --- | --- | --- |
| Agent acts on notification | **Met on system-level channels** — imperative + problem-specific footer produced `res`-first behavior and the only deadline-completed run (S2b `sysdir`); post-fix product payload verified to trigger `res disk`/`res status` first (S2c); real `claude-code` hook E2E on macOS confirms identical contract delivery | Single-run samples per variant (MiniMax-M3); real-runtime agent turn blocked by account billing on both hosts — delivery verified, behavior assumed equivalent to system-prompt injection arm |
| Whole-drive breakdown questions | **Partial — tuned on Windows host** | `res disk` covers configured `inventory.roots`; `~/AppData` + 300 s deadline yields partial-but-decisive data (vhdx culprit surfaced). Full recursive accounting remains out of scope — agents pair `res` with `gdu` etc. |
| pi/other runtime native adapter | Out of scope | Only contracts verified on real machines are shipped; pi injection was eval scaffolding |
| Codex runtime verification | Blocked | ChatGPT usage limit until 2026-11-30 (Windows); Mac Codex logged in but hook contract unverified → not wired |
| Claude Code agent-turn verification | Blocked (environmental) | Account billing past due on both hosts; hook delivery itself verified on macOS real session |
| resource-efficiency skill availability | Pending distribution | Guidance line references the skill; not yet installed in any runtime (aude-skills release → skills-lock pending). The completed S2b run succeeded without it |
| Linux non-WSL physical device | None available | CI + WSL2 coverage |
| 24 h soak | Representative-window extrapolation | documented in `cumulative-cost.md` |
