# Requirements — canonical hierarchy

`res` keeps requirements, design decisions, implementation contracts, and
acceptance conditions traceable across four layers. Do not merge these layers
into one document.

| Layer | Location | Role |
| --- | --- | --- |
| Input materials | `docs/requirements/input/` | Verbatim source documents. Never edited after import; provenance recorded in `input/README.md`. |
| Revised specification | `docs/requirements/spec.md` | The canonical requirement set after third-party review disposition. Requirement IDs (`REQ-*`) are defined here. |
| Review disposition | `docs/requirements/review/` | Per-finding record mapping each review comment to spec/acceptance changes or a documented rejection rationale. |
| Design decisions | `docs/adr/` | Long-lived decisions (ADR-NNNN). |
| Implementation contracts | `docs/specs/` | Behavior/contracts derived from `spec.md` for implementers. |
| Traceability | `docs/requirements/traceability.md` | `REQ-*` → design → contract → acceptance → Issue mapping. |

## Status

- `input/` — awaiting upload of the two source documents (product concept /
  technical spec / implementation plan, third revision; third-party review,
  READY WITH CHANGES, 9 findings). See `input/README.md`.
- `spec.md`, `review/`, `traceability.md` — pending until inputs land.

Product definition and non-goals are fixed by the input materials and must be
preserved verbatim in intent; scope expansion into execution wrappers,
inter-agent coordination, distributed synchronization, or execution-permission
management is prohibited.
