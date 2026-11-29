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
| macOS `mac` (100.83.203.34, arm64, macOS 27.2.1) | darwin aarch64 | `cargo install` in progress at eval time | launchd (StartInterval=240) — pending `res setup` | pending | this document, §macOS |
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
  treated as an instruction. Filed as Issue #50 → fixed in PR #51
  (footer now reads `Details: run `res context` for live data`).
  Post-fix agent behavior is **not yet re-verified** — recorded as a
  residual gap, not claimed.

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
- No agent-runtime hook is configured on the Mac yet, so the
  notification leg there is unwired (collector side fully live).

## Unmet items and reasons

| Item | Status | Reason |
| --- | --- | --- |
| Agent acts on notification (run `res context`) | Unmet → fix merged, re-verify pending | Footer was informational; Issue #50/PR #51 makes it imperative; no post-fix agent run yet |
| pi/other runtime native adapter | Out of scope | Only contracts verified on real machines are shipped; pi injection was eval scaffolding, not a product adapter |
| Codex runtime verification | Blocked | ChatGPT usage limit until 2026-11-30 |
| Claude Code non-interactive verification | Blocked | OAuth expired on this machine during eval |
| macOS collector/plugin live run | Collector verified live; plugin unwired | launchd collect works on real hardware; no agent runtime hook configured on the Mac |
| 24 h soak | Representative-window extrapolation | documented in `cumulative-cost.md` |
