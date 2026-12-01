# AGENTS.md — res root agent contract

This is the always-on dispatcher contract for AI agents working on `res`.
It is intentionally short; details live in project-local Skills under
`.agents/skills/` and canonical docs under `docs/`.

The [project operating profile](.agents/skills/github-delivery/SKILL.md) is the
current `rebuildup/aude-skills` release-driven-solo model. Upstream distribution
source: `rebuildup/aude-skills`, pinned at tag `v0.15.0`
(commit `388d6e3e01757a4aede3efd69d7171cbc0bf9435`) via `skills-lock.json`.

## 1. Project identity and boundary

- `res` (Device Resource Utility) is a local-first CLI that measures and
  reports device resource usage/cost for development workloads.
- Implemented in Rust. CLI name: `res`. Canonical remote:
  `https://github.com/rebuildup/res.git`.
- Non-goals (do not extend scope into these): execution wrappers, inter-agent
  coordination, distributed synchronization, execution-permission management.
- Product definition, requirements, and acceptance criteria live in
  `docs/requirements/` — read the canonical spec there before implementing
  product behavior. Do not duplicate spec text into Issues or code comments.

## 2. Canonical sources

- released source state: `main`
- active release integration: `release-x-y-z` (current: see `git branch -r`)
- durable work items: GitHub Issues (Japanese title/body)
- review/integration evidence: GitHub Pull Requests
- requirements/spec/ADRs: `docs/requirements/`, `docs/specs/`, `docs/adr/`
- verification evidence: `docs/verification/`
- secrets: none required by the product; do not add secret handling without an ADR

## 3. Bootstrap and validation

```bash
mise install          # toolchain (rust via rust-toolchain.toml, bun for skills)
mise run check        # fmt --check + clippy -D warnings + cargo test
mise run skills-bootstrap   # restore .agents/skills from skills-lock.json
```

## 4. Work start

Follow `.agents/skills/github-delivery/SKILL.md`:

- one top-level GitHub Issue -> branch named only by the Issue number -> one ticket PR
- first meaningful commit -> push -> PR immediately (Draft while incomplete)
- ticket PRs target the active `release-x-y-z` branch; `release-* -> main`
  requires explicit user authorization and merge-commit method only

Before deciding anything non-trivial, read
`.agents/skills/engineering-decisions/SKILL.md` for the decision precedence and
what must be escalated to the user.

## 5. Code and prose

- For any code creation/change, first read the surrounding structure, then
  follow `.agents/skills/code-naming/SKILL.md` and
  `.agents/skills/system-quality/SKILL.md`; reconcile impacted existing code in
  the same change.
- Before writing persistent prose (README, ADR, Issue, PR, commit), use
  `.agents/skills/writing-discipline/SKILL.md` (Japanese prose additionally
  uses `.agents/skills/natural-japanese/SKILL.md`).
- Recovery: resume from Issue / PR / branch / committed docs, not conversation
  history (`.agents/skills/agent-recovery/SKILL.md`).

## 6. House rules

- Source code, identifiers, comments, dev logs, and commit messages: English.
  Internal docs, Issues, PRs, review discussion: Japanese.
- Commit message format: `<work-prefix>: <very short title>`.
- Text search: `rg` / `rg --files`.
- Do not add new `.py` scripts; use the project language (Rust) or shell.
- New container definitions use `Containerfile`.
- Project-specific rules live in this repository, not in global config or
  agent-private memory.
- `tdd` skill (`.agents/skills/tdd/SKILL.md`) is manual-invocation only; route
  to it by path when the user asks for TDD or a regression test.

## 7. Skill responsibility map

| Capability | Skill (path under `.agents/skills/`) | Use when |
| --- | --- | --- |
| delivery | github-delivery | Issue/branch/PR/release lifecycle |
| release planning | linear-release-control | release goal/health/portfolio (Linear; GitHub-side facts stay canonical) |
| recovery | agent-recovery | resume after interruption |
| orchestration | parallel-orchestration | decompose/delegate to subagents |
| quality gate | quality-gate | verification levels, gates, CI |
| design before build | design-refinement | non-trivial feature/architecture design |
| engineering decisions | engineering-decisions | any implementation/design decision |
| debugging | diagnosing-bugs | reproducible failures |
| tdd (manual) | tdd | only on explicit user request or obvious cheap regression test |
| code review | code-review | diff review against standards + spec |
| correctness | correctness-assurance | invariants and minimal sufficient guarantees |
| naming | code-naming | any code create/change/rename |
| security advisory | security-maintenance | dependency vulnerability intake |
| estimation | agent-delivery-estimation | mid/long-term release planning |
| onboarding | onboarding | docs for fresh contributors |
| prose | writing-discipline, natural-japanese | persistent reader-facing prose |
| interaction | interaction-discipline | user-facing interaction |
| policy evaluation | policy-evaluation | changing skills/policy |
| skill selection | skill-selection | choosing which skills to adopt |
| system quality | system-quality | init/new feature/requirement change |
| worktrees | worktree-workflow | worktree lifecycle, Cargo build cache |

## 8. constitution / operating profile pointers

- Upstream constitution: `rebuildup/aude-skills` `constitution/CONSTITUTION.md`
  (read at the pinned revision when a guarantee question arises)
- Operating model: release-driven-solo profile, materialized by the Skills
  above and `quality/profile.yaml`
