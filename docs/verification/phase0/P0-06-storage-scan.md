# P0-06: Storage scanning cost

- Date: 2026-11-29
- Tool: `walkdir 2` (same crate family skill-graph uses for discovery)
- Evidence: `evidence/p0-06-scan-desktop.jsonl`

## Results

Target: `C:\Users\rebui\Desktop` (real dev tree with node_modules, builds,
videos).

| Iteration | Files | Dirs | Bytes | Elapsed |
| --- | --- | --- | --- | --- |
| cold | 43,032 | 7,691 | 7,355,563,244 (~7.3 GB) | 3360 ms |
| warm | 43,032 | 7,691 | same | 722 ms |

0 errors; metadata (`entry.metadata()`) included per file.

## Implications for res

- Full-tree scans are cheap enough at minute+ cadence on a dev-sized tree,
  but not per-second. Scans should be scheduled/incremental, not continuous.
- Exclude lists (node_modules, target, .git internals where irrelevant) will
  dominate real-world cost; the spec's scan scope decides the budget.
- `walkdir` is adequate; no need for a custom traversal or OS-index
  dependency (Everything/Spotlight) for v1.

## Unverified

- Larger trees (whole `$HOME`, multi-TB drives) — Desktop is representative
  of a dev workspace, not of an entire user profile.
- NTFS vs ReFS vs network-drive behavior.
- Hardlink/junction cycle handling (follow_links=false used; reparse-point
  semantics on Windows not deeply tested).
