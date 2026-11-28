# Refresh contract

Implements: `REQ-CLI-03`, `REQ-COL-03`, review disposition R6.
See `collector.md` for the shared execution pipeline.

## Command

```
res refresh [system|runtime|inventory|connectivity|all]
res refresh --json [category]
```

- No category → `system` (the lightest category).
- `all` → every enabled category.
- Disabled categories are skipped, not errors.
- There is intentionally no `--force`; frequency limiting always applies.

## Result actions (JSON `results[].action`)

| action | meaning |
| --- | --- |
| `executed` | measurement ran and batches committed |
| `reused_fresh` | last success younger than 60 s; no new measurement |
| `skipped_in_progress` | another run holds the category lock |
| `skipped_not_due` | category disabled (or not due for `collect`) |
| `failed` | collector error or commit failure; a failed observation was still recorded |

Reusing a fresh result exits 0 — reuse is normal processing, not failure
(REQ-CLI-04).
