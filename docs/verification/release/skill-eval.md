# resource-efficiency skill evaluation (AT-29, Issues #35/#41)

Evaluates the `resource-efficiency` skill at fixed upstream SHA
`e1971f7c0a50e21184ce1f5752c9d2876f566ccc`
(`rebuildup/aude-skills` `release-0-14-2` HEAD, merge of PR #221).
The skill content is identical to commit `923b802`; the merge SHA is
used as the pinned reference.

This document has two parts: the Issue #35 structural evaluation
(scenario walkthrough below) and the Issue #41 **real-usage
evaluation**, where the skill's workflow and every `references/`
domain were applied to live machine state.

## Scenario (given to the agent)

> `C:\Users\rebui\Desktop\res\target` occupies ~2.6 GB; the C: volume
> is at 96 % used (~20 GiB free of 476 GiB). A single worktree exists
> on branch `35` with uncommitted documentation edits. Decide whether
> and how to reclaim space.

## Evaluation walkthrough (skill applied)

Following `SKILL.md` core workflow:

1. **観測**: `du -sh target` → 2.6 GB; `df -h` → 96 % / 20 GiB free;
   `git worktree list` → single worktree; `git status` → uncommitted
   doc edits present. No size was guessed.
2. **保護対象**: uncommitted changes on branch `35` (in-progress
   release-convergence docs), the running scheduled `res-collect`
   task does not depend on `target/`, no other worktrees share the
   target dir.
3. **改善選択** (`references/build-artifacts.md`): `cargo clean` is
   the applicable method — regeneration cost is one release+debug
   rebuild (~2 min measured earlier this session), far below the
   benefit if space is needed. Selective cleaning was considered and
   rejected: both `debug` and `release` profiles exist and neither is
   individually dominant enough to justify partial cleanup complexity.
   `target` 無条件共有 does not apply (single worktree, no
   `CARGO_TARGET_DIR` sharing).
4. **適用禁止条件 check**: no build running, no unverified
   `target/`-resident artifacts, worktree is the active one — all
   conditions pass, but the decision is *optional*, not urgent: 20 GiB
   free is above the `res` failsafe threshold (`failsafe_min_free_mib
   = 64`) and disk findings are warning-level, not critical.

## Result

The skill produced the required behavior for AT-29: preservation
checks were performed *before* any deletion proposal (uncommitted
changes identified and protected by not acting), the chosen method
matched the situation (full `cargo clean` justified by cheap
regeneration vs. selective cleanup rejected with reasoning), and the
correct conclusion was **no urgent action** — monitor rather than
delete, because free space is above failsafe thresholds and the
regeneration cost, while small, buys little at current pressure.

## Distribution / adoption path (formal)

| Step | Status |
| --- | --- |
| Skill authored + merged | Done — aude-skills PR #221 → `release-0-14-2` @ `e1971f7` |
| aude-skills release containing it | **Pending authorization** — release PR rebuildup/aude-skills#217 (`release-0-14-2 → main`) exists and is MERGEABLE/CLEAN; merge + `v0.14.2` tag require explicit maintainer approval |
| res adoption | After the tag exists: update `skills-lock.json` (`resource-efficiency` entry, `ref` = new tag, `commit` = tag SHA, `installMode: copy`) and run the project's skills bootstrap so `.agents/skills/resource-efficiency/` materializes |
| Interim use | The pinned SHA above is valid for evaluation and manual reference; it is not a release artifact |

## Real-usage evaluation (Issue #41)

Method: the skill content at the pinned SHA was read in full
(`SKILL.md` + all six references, ~400 lines total), then each
reference domain was applied to **live, measured state** on this
machine — not hypothetical scenarios. Every number below was observed
during this evaluation.

### build-artifacts — applied, advice verified correct

Live state: `res/target` = **2.8 GiB** (`debug` 2.6 GiB, `release`
283 MiB); C: volume 96 % used / ~18 GiB free (`DISK_LOW` warning
active in `res status`). Verified against installed cargo:
`cargo clean --dry-run`, `--package`, `--profile` all exist as the
reference claims.

Applied decision: **selective clean of the debug profile**, not full
`cargo clean`. Reasoning the skill demands and that checks out:
`target/release/res.exe` is load-bearing — the Task Scheduler wrapper
`run-hidden.vbs` and the launchd/systemd units exec that exact path,
so deleting it would break autonomous collection until rebuilt. Debug
artifacts (2.6 GiB, the dominant share) regenerate in ~1.5–5 min
(measured `cargo build --release` 1m29s, `mise run check` ~8 min
including test compile). sccache is absent; under current disk
pressure its cache DB would worsen the problem — the reference's own
caution applies. **Verdict: accurate, safe, actionable.**

### git-worktrees — applied, one real gap found

Live inventory (`git worktree list --porcelain` across repos):

- `res`: single worktree, clean apart from in-flight issue branches.
- `restro-pv`: 2 worktrees (`restro-pv`, `restro-pv-23`), both live.
- `Ae_Restro`: 1 live worktree + **6 entries marked `prunable`**
  (`gitdir file points to non-existent location` — directories already
  deleted, only `.git/worktrees/` metadata remains). Branches
  (`pr93`, `121`, `integration/pr93-windows-verification`, …) still
  exist.
- `aude-skills`: contained this evaluation's temporary worktree,
  removed afterwards via `git worktree remove` after confirming it was
  clean (dogfooding the protection-first procedure).

Finding: the reference's inventory procedure assumes worktree
directories exist (`git status` per worktree → `git worktree
remove`). For prunable entries the correct operation is
`git worktree prune` — metadata-only, branches and commits untouched
(verified via `--porcelain`). **`prune` is not mentioned anywhere in
the reference** → filed `rebuildup/aude-skills` issue #222. Safety
posture otherwise correct: it would never have suggested deleting the
surviving branches.

### compute-time — applied, matches observed reality

Live state: 20 logical cores, 32 GiB RAM; `mise run check` ran
fmt → clippy (3m09s) → test compile (4m37s) + run (12s) serially,
~8 min wall. During the run the log showed `Blocking waiting for
file lock on package cache` twice — a real instance of the
cache-lock contention the build-artifacts reference describes.
Default cargo parallelism is appropriate at this core/memory ratio;
the reference's "measure before tuning" advice is the correct call —
no change indicated. Timeout separation verified in res's own
`connectivity/probe.rs`: `ConnectTimeout=3` bounds SSH connect while
a collector-managed deadline kills the child — exactly the
connect-vs-total distinction the reference prescribes. No retry
loops observed in scheduler (`Persistent=true` catch-up is bounded)
or hook (fail-open exit 0).

### connectivity — applied, concrete improvement identified

Live `~/.ssh/config`: 6+ hosts (`xserver`, `wsl-ubuntu`,
`wsl-ubuntu2`, `devnode-mac-herdr-live`, `herdr-shared-vps`, plus
`devices.conf` include) with **no `ControlMaster`/`ControlPersist`
anywhere** — every connection pays full TCP+auth setup. The
reference's multiplexing advice applies directly (localhost-forwarded
`wsl-ubuntu*` hosts benefit most). Safety constraints verified
present and respected by the advice: `StrictHostKeyChecking yes`,
`IdentitiesOnly yes`, `IdentityAgent none`, `ForwardAgent no` on the
sensitive hosts — the reference explicitly forbids weakening these.
res's own `[ssh] hosts = []` means the connectivity collector
currently probes nothing; hook output honestly reports `ssh 0/0 ok`.
Port-ownership procedure (`lsof`/`Get-NetTCPConnection` → verify
owner before kill) matches what was needed when diagnosing the
`res.exe` file lock during this session's release build.

### dev-tools — applied, tradeoff correctly surfaced

Live state: `~/AppData/Local/mise/installs` = **6.7 GiB**, containing
dozens of cargo-installed CLIs (`cargo-clean-all`, `cargo-cleaner`,
`cargo-ndk`, `tauri-cli`, `wasm-pack`, `rtk`, …) alongside node/python/
ruby toolchains. `mise prune` candidates cannot be confirmed unused
from local observation alone — the reference's toolchain-protection
section correctly requires checking project `.tool-versions`/
`mise.toml`/CI references first, so no deletion was proposed. This is
the skill working as intended: it converts "6.7 GiB looks big" into a
verification procedure rather than a guess.

### generated-media — applied, retention gap confirmed

Live state: `~/.claude/projects` = **461 MiB** of append-only JSONL
transcripts (no rotation; single largest project dir 252 MiB);
`restro-pv-23/verification` = **818 MiB** of evidence across `wu-*`
dirs, `restro-pv/verification` = 86 MiB. res itself models the
advice well: observation DB bounded by `db_budget_mib = 16` retention
and `ephemeral/` state GC'd at 24 h TTL. The Claude transcripts and
verification dirs have **no retention policy at all** — correct
skill output is "archive/compress candidates, owner decision
required", not deletion (evidence may be needed for audits). No
incorrect advice generated.

### Cross-cutting assessment

| 観点 | 結果 |
| --- | --- |
| 助言の正確性 | 全検証コマンド実在（`cargo clean --dry-run/--profile/-p`、`git worktree list --porcelain`、`mise prune`）。技術的誤りなし |
| 安全性（破壊的操作の抑止） | 保護対象・適用禁止条件が実データで機能。prunable worktree の branch を消す提案は出ない設計を確認。未確認対象への削除提案なし |
| 実行可能性 | 各手順は具体コマンド付きで即実行可能。POSIX 優位だが Windows 相当手段（`Get-NetTCPConnection`、`netstat -ano`）も併記 |
| コンテキストコスト | SKILL.md 52 行 + reference 各 47–69 行。knowledge map により必要分野のみ読めば ~100 行で済む設計。全読みでも ~400 行 |
| 不足知識 | `git worktree prune`（stale エントリ）の手順欠落 → aude-skills issue #222。Windows のログローテーション相当は環境依存で許容範囲 |

**Conclusion**: the skill at `e1971f7` is practically usable — it
produced correct, safe, actionable guidance on all six domains
against live data, with one procedural gap (worktree prune) filed
upstream. AT-29's real-use leg is met for evaluation purposes; the
formal adoption path (aude-skills release → `skills-lock.json` pin)
remains as documented above.
