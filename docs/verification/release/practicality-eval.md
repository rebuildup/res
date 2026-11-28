# Practicality evaluation (spec §12)

Compares configurations A–E on equivalent development load and checks
the 9 success conditions. This document records what is measurable in
the verification environment and what remains for real-use evaluation.

## Configurations

| Config | Contents |
| --- | --- |
| A | Current environment, no tooling |
| B | Existing tool settings improved (caches, configs) |
| C | A/B + Resource Utility (`res`) scheduled collection |
| D | C + Agent Plugin auto-notification (`res hook`) |
| E | D + `resource-efficiency` Skill available to the agent |

## Measurable observations (this environment)

- **C vs A/B — state availability without agent effort**: `res status`
  / `res context` return fresh categories, headline metrics, findings
  in ~50 ms with zero measurement side effects (AT-02/AT-21). Before
  `res`, equivalent answers required manual `df`/`Get-Process`/Task
  Manager inspection per question.
- **D — proactive receipt**: SessionStart hook injects a ~350-byte
  summary including the live `DISK_LOW` finding (C:\ at ~4–5 % free)
  without any CLI invocation by the agent (AT-18). Repeated events
  stay silent (AT-19).
- **Concrete problem location**: findings carry `cli` pointers
  (`res disk --volume C:\`) and evidence values; inventory highlights
  expose classified paths when roots are configured (AT-11 mechanism
  unit-verified; production `inventory.roots` currently empty).
- **Self-cost**: see `cumulative-cost.md` — ~0.5 MiB DB after ~1.6 h,
  sub-100 ms per invocation, notifications bounded and deduplicated.
- **Non-interference**: uninstall leaves all dev commands untouched
  (AT-26); collectors never delete files, stop processes, or run git
  operations (AT-28).

## Success conditions (spec §12) — assessment

| # | Condition | Assessment |
| --- | --- | --- |
| 1 | Agent-independent measurement | Met — OS scheduler collects with zero agents (AT-01) |
| 2 | Per-environment canonical state | Met — Windows and WSL keep separate DBs/environments; host capacity referenced, not merged (AT-17) |
| 3 | Duplicate measurement suppression | Met — due-interval + in-progress lock + `reused_fresh` (AT-07/AT-32) |
| 4 | Automatic state receipt | Met for supported runtimes — Claude Code adapter verified live (AT-18/19) |
| 5 | Concrete problem location | Met — findings include target, evidence values, suggested read command |
| 6 | Situation-appropriate efficiency | Partial — skill shipped (aude-skills#220/PR#221); real-use selection not yet evaluated (AT-29) |
| 7 | No added dependency/execution constraint | Met — fail-open hooks, uninstall-safe, no wrapper/daemon beyond OS scheduler (AT-26/AT-28) |
| 8 | Tool's own cumulative cost small | Met within measured window — budgets in `cumulative-cost.md`; 24 h soak pending |
| 9 | Reduced investigation/incident/human cost | Partial — plausible from D/E but requires real-use comparison; not claimed |

## Honest conclusion

Conditions 1–5, 7–8 are verified or strongly evidenced. Conditions 6
and 9 depend on real agent usage of the `resource-efficiency` skill,
which is not yet released through aude-skills (merged to
`release-0-14-2`, pending next aude-skills release and a `res`
skills-lock update). Condition 8's 24 h figure is extrapolated from
measured per-invocation costs, not soaked.

**Release recommendation**: proceed with release noting AT-29/AT-30
real-use items as follow-up verification once the skill is distributed
and a soak window has run; do not represent those two as fully verified.
