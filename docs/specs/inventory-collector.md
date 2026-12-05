# Inventory Collector contract

Implements: `REQ-INV-01`..`REQ-INV-07`, `REQ-CLI-02` (`disk --top/--volume`
semantics), diagnostics `LARGE_BUILD_ARTIFACTS` / `LARGE_CACHE` /
`INVENTORY_INCOMPLETE` (REQ-DIA-03 subset).
Source: `docs/requirements/spec.md` §4.5, §17 (in doc); AT-11, AT-12.
Depends on: `collector.md` (pipeline), `storage.md` (`storage_inventory`
latest-result table), `retention.md` (failsafe drop list), `cli.md`.

## Scope and batches

One `ObservationBatch` per configured `[[inventory.roots]]` entry;
`scope_key` = the expanded root path (stable, unique per root —
REQ-CFG-02 scope separation). `root_key` on every `storage_inventory`
row equals that scope.

- Roots come only from `[[inventory.roots]]` (expanded via
  `Config::expand_path`). The home directory and filesystem roots are
  never scanned implicitly (REQ-INV-01).
- Canonical-duplicate roots are scanned once (REQ-INV-05).
- Zero configured roots → one `success` batch on scope `local` with
  `inventory.roots.configured=0`; scheduled runs do not raise
  `COLLECTION_FAILED`.
- Per-root storage caps (REQ-INV-02): top 50 entries by apparent size;
  500 entries total across all roots per run (`MAX_ENTRIES_TOTAL`).
  The run budget is shared fairly across the scanned roots: the early roots
  may take up to the per-root cap only while the roots after them still fit
  in the budget, so one wide root cannot starve the later ones. What an
  earlier root leaves unused carries over to the roots after it, within the
  per-root cap. Roots without a share left get a `partial` batch
  (`entry_budget_exhausted`) without scanning.
- `res disk` shows top 10 entries per root by default (`--top N`).

## Measurement (REQ-INV-02/03)

Per candidate path stored in `storage_inventory`:

| Field | Meaning |
| --- | --- |
| `path` | absolute path as scanned |
| `category` | deterministic class (below) |
| `apparent_bytes` | sum of logical file sizes in the subtree |
| `allocated_bytes` | sum of filesystem-allocated bytes, `NULL` when unobtainable |
| `size_quality` | `exact` when allocation was measured, `estimated` for apparent-only |
| `last_modified_at` | newest mtime inside the subtree (a fact, not a usage/deletion signal) |

- `apparent_bytes` is always the logical byte sum. `allocated_bytes`
  uses `st_blocks` on unix; Windows has no std API for per-file
  allocation → `NULL` + `estimated` (REQ-INV-03: never fake precision).
- Parent/child totals are never summed into a combined figure; entries
  may nest and readers must not add them. The root total is reported
  separately via `inventory.root.*` samples.
- Sizes say nothing about reclaimable space; they are review candidates
  only (REQ-INV-07).

## Scan rules (REQ-INV-05)

Iterative post-order walk (`src/inventory/scan.rs`), deadline-aware:

- Symlinks are never followed — cycles are impossible by construction.
  Link entries themselves are counted but contribute no size.
- Directories on a different filesystem/device than the root are not
  descended into (`fs_boundaries` counter). Cross-FS coverage is
  explicit opt-in: configure the mount as its own root.
  - unix: `st_dev` comparison; windows: path-prefix (drive/UNC)
    comparison — junctions/mount points are reparse points already
    skipped as links.
- Unreadable directories/files increment `errors` and are reflected in
  the result; they do not abort the scan.
- The run deadline stops descent; already-measured partial totals still
  propagate upward. `timed_out`/`errors` ⇒ `stats.complete() = false`.
- The run deadline is fairly divided across the roots that will actually
  be scanned: each scan gets at most `remaining_time / roots_left`, so a
  single huge root cannot consume the whole deadline and leave later
  roots with `deadline_exhausted` and no measurement. Roots that finish
  early donate their unused share to later roots.

## Completeness contract (REQ-INV-02/05, AT-12)

Every per-root batch carries scan-counter samples
(`resource_key` = root path):

- `inventory.scan.complete` (1/0), `.entries_seen`, `.dirs_seen`,
  `.errors`, `.fs_boundaries`, `.timed_out`
- `inventory.entries.stored`, `.entries.omitted`
- `inventory.root.apparent_bytes`, `.allocated_bytes`

Outcome mapping:

| Condition | outcome | error_code |
| --- | --- | --- |
| scan complete, no errors | `success` | — |
| deadline hit during scan | `partial` | `deadline_exceeded` |
| unreadable entries | `partial` | `scan_incomplete` |
| entry budget exhausted / run deadline before root | `partial` | `entry_budget_exhausted` / `deadline_exhausted` |
| root missing/not a dir, scan IO error | `failed` | `inventory_root_unavailable` / `inventory_scan_error` |

A `partial` batch is still a *data* observation (retention keeps it)
but is never presented as a complete inventory: `res disk` shows the
outcome + completeness counters, and `INVENTORY_INCOMPLETE` fires.

## Classification (REQ-INV-04)

`classify()` is deterministic — path shape only, no LLM, no content
reads. Precedence: extension rules → name rules → component markers →
`"other"` fallback (matching is case-insensitive):

| Category | Rule |
| --- | --- |
| `virtual-disk` | extension `vhd`/`vhdx`/`vmdk`/`qcow2`/`img` |
| `log` | extension `log`, or name `log`/`logs` |
| `temporary-artifact` | extension `tmp`/`temp`/`part`/`bak`, or name `tmp`/`temp`/`.tmp`/`temporary`/`scratch` |
| `javascript-dependency` | name `node_modules`/`bower_components` |
| `rust-build-artifact` | name `target` |
| `git-worktree` | name `.git`; selected `"other"` dirs containing a `.git` entry upgrade via `classify_git_aware` |
| `package-cache` | components `.npm`,`_cacache`,`.pnpm-store`,`pnpm-store`,`.yarn`,`npm-cache`,`.cache`,`pub-cache`; consecutive pairs `.cargo/registry`,`.cargo/git`,`go/pkg`,`pkg/mod` |
| `toolchain` | components `.rustup`,`rustup`,`.nvm`,`nvm`,`.volta`,`.pyenv`,`pyenv`,`.rbenv`,`rbenv`,`.sdkman`,`sdkman`,`asdf`,`mise`,`.nodenv`,`nodenv`,`.dotnet`,`dotnet` |
| `other` | fallback — ambiguous targets stay unclassified |

## Read path (`res disk`)

- `res disk` gains an inventory section: per root — outcome,
  completeness state, root total, top-N entries (default 10,
  `--top N`), stored/omitted counts.
- `--volume <q>` also substring-filters inventory root keys.
- Entries carry path/category/apparent/allocated/quality/mtime —
  the "具体的確認対象" required by spec §5.3.

## Diagnostics

- `INVENTORY_INCOMPLETE` (warning): latest data observation is
  `partial` or `scan.complete=0` for a scope.
- `LARGE_BUILD_ARTIFACTS` (info): `rust-build-artifact` entries
  ≥ 1 GiB apparent in the latest data observation.
- `LARGE_CACHE` (info): `package-cache` entries ≥ 1 GiB.
- All are review candidates with evidence paths — never deletion or
  safety verdicts (REQ-INV-07, REQ-DIA-05).

## Non-goals

No automatic deletion/cleanup, no capacity forecasting, no content
inspection, no following of links, no unconditional home/root scans.
