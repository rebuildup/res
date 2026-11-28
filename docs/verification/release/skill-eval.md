# resource-efficiency skill evaluation (AT-29, Issue #35)

Evaluates the `resource-efficiency` skill at fixed upstream SHA
`e1971f7c0a50e21184ce1f5752c9d2876f566ccc`
(`rebuildup/aude-skills` `release-0-14-2` HEAD, merge of PR #221).
The skill content is identical to commit `923b802`; the merge SHA is
used as the pinned reference.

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
| aude-skills release containing it | **Pending** — requires `release-0-14-2 → main` release PR and tag (e.g. v0.14.2) by the maintainer; not created here because release→main requires explicit authorization |
| res adoption | After the tag exists: update `skills-lock.json` (`resource-efficiency` entry, `ref` = new tag, `commit` = tag SHA, `installMode: copy`) and run the project's skills bootstrap so `.agents/skills/resource-efficiency/` materializes |
| Interim use | The pinned SHA above is valid for evaluation and manual reference; it is not a release artifact |

## Residual

- AT-29's "real use" leg is partially met: the decision quality was
  verified by applying the skill to a live scenario, but no external
  agent has yet run it in production. That check completes naturally
  once the skill is distributed via the path above.
