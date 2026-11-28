# ADR-0001: Toolchain, agent environment, and delivery model

- Status: Accepted
- Date: 2026-11-29

## Context

`res` is a new Rust CLI project initialized under the `rebuildup/aude-skills`
release-driven-solo operating model. The project needs a reproducible
toolchain, project-local agent Skills, a worktree lifecycle, and CI that
matches the declared quality profile without presuming a service backend.

## Decision

- **Language/toolchain**: Rust, pinned by `rust-toolchain.toml`
  (`channel = "1.100.0"`, components `rustfmt`, `clippy`). `mise.toml` does not
  duplicate the Rust pin; it provides `bun` (exact `1.4.5`) for Agent Skills
  management only.
- **Agent Skills**: project-local copies under `.agents/skills/` installed
  with `bunx skills add --copy`, tracked by `skills-lock.json`.
  - `rebuildup/aude-skills` skills pinned at tag `v0.14.1`
    (commit `2ac7951c01cdce3a59dade7eb6434e9b13382cb8`).
  - `rebuildup/writing-skills` (`writing-discipline`, `natural-japanese`) at
    commit `15b4c08344be401ef06472fea839079db13c0586` (no tags published).
  - `mattpocock/skills` (`diagnosing-bugs`, `code-review`) at commit
    `bbadaa631c37af594e5a05c9cefacd9956136b18`.
  - `cursor/plugins` (`tdd`, manual invocation) at commit
    `b7b93c36be9bcc36a74db438e0fd385d660bc559`.
- **Worktrees**: Worktrunk (`wt`) as the authoring frontend where available;
  frontend-independent setup/teardown entry points are `mise run
  worktree-setup` / `worktree-teardown`, wired in `.config/wt.toml`.
  `target/` is never shared between worktrees; no `.worktreeinclude` seed for
  `target/` on NTFS/ext4 hosts (reflink unavailable).
- **CI**: single `ci.yml` job on `windows-latest` running the same commands as
  `mise run check` (`cargo fmt --check`, `clippy -D warnings`, `cargo test`),
  triggered by `pull_request` and pushes to `main`/`release-*`. No required
  status check names (ADR-0016 baseline of the operating profile).
- **Delivery**: release-driven-solo profile. Ticket branches are Issue-number
  only; ticket PRs target `release-x-y-z`; `release-* -> main` requires
  explicit user authorization and merge-commit method.
- **Secrets**: none. The product is a local measurement CLI; Infisical and
  secret-management skills are intentionally not adopted.
- **Linear**: `linear-release-control` skill is installed for future use, but
  no Linear Project is created yet — no Linear access is configured in this
  environment. Release planning state currently lives in GitHub Issues and
  `docs/`; revisit when Linear access exists.

## Consequences

- Fresh clone bootstrap: `mise install` + `mise run skills-bootstrap` +
  `mise run check`.
- Skills updates go through `bunx skills update -p -y` with diff review; lock
  file commits pin provenance.
- OS-specific verification (Windows counters, WSL interop, Task Scheduler,
  storage scanning) is evidence-based under `docs/verification/`, not a CI
  gate, until a repeatable runner exists.

## Re-evaluate when

- The spec requires a different storage/runtime stack or additional platforms.
- Linear access is provisioned and release planning moves to Linear Projects.
- A second contributor or CI-hosted device lab makes native verification
  gateable in CI.
