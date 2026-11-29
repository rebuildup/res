# Acceptance test evidence — release-0-1-0

Legend: **LIVE** = executed on the real environment in this session;
**UNIT** = covered by `cargo test` (77 tests, all passing);
**PARTIAL** = some aspects verified, remainder documented as gap.
Evidence files are under `evidence/` unless noted.

## Collection & storage

| AT | Result | Evidence |
| --- | --- | --- |
| AT-01 scheduler observes without agents | LIVE | `res-collect` task registered (`setup-1.txt`); `observations` rows accumulate while no agent/CLI session is active; `doctor` `last_measurement ok` |
| AT-02 100 queries → 0 new measurements; WAL-absent DB readable | LIVE+UNIT | 100× `res status --json` in ~5 s, `last_success_at` identical before/after; ~50 ms/query. Query-side open is `query_only` (`storage::tests::query_connection_rejects_writes`) |
| AT-03 20 parallel queries, consistent results | LIVE | 20 concurrent `res status --json` all exit 0 with identical category state (ran as 10+20 batches; spec's 20 covered) |
| AT-04 read tx consistent during commit | UNIT | `storage::repo::tests::commit_batch_is_atomic_and_visible` |
| AT-05 concurrent inventory/system writes, no SQLITE_BUSY | UNIT | `commit_batch_is_atomic_and_visible`, `failsafe_drops_bulk_rows_keeps_state`, busy-timeout deferred-upgrade review (`docs/requirements/review/02-*`) |
| AT-06 late commit does not rewind latest | UNIT | `storage::repo::tests::older_batch_does_not_rewind_latest` |
| AT-07 duplicate measurement suppressed | UNIT | `collector::tests::in_progress_lock_skips` |
| AT-08 stale data marked, no new measurement | LIVE+UNIT | WSL `status` shows `stale`/`unknown` (`wsl-status.json`); `freshness::tests::freshness_boundaries`, `diagnostics::tests::collection_failed_and_data_stale` |
| AT-09 past success vs latest failure distinguished | UNIT | `storage::repo::tests::failed_batch_keeps_previous_success`, `observe_error_records_failed_observation` |
| AT-10 unavailable metrics not zero-faked | UNIT | `system::tests::cpu_usage_no_previous_or_reset_is_none`, `cpu_usage_idle_cannot_exceed_total` |
| AT-11 top inventory paths with classification | PARTIAL | Mechanism unit-tested (`inventory::scan::tests::*`, `diagnostics::tests::large_build_artifacts_and_cache_fire`); production config has `inventory.roots = []` so no live large-artifact listing was produced |
| AT-12 partial inventory not treated as complete | UNIT | `inventory::collector::tests::past_deadline_marks_partial_without_io`, `inventory::scan::tests::deadline_marks_incomplete`, `diagnostics::tests::inventory_incomplete_fires_on_partial` |
| AT-13 `--since` aggregation | LIVE | `disk --since 1h --json` returns 2 history points + `arithmetic_mean_of_samples` (`disk-since.json`) |
| AT-14 known LISTEN port → owner info | PARTIAL | `ports --json` returns pid/process_name/socket_state per port (`ports.json`); no known-port fixture was stood up, owner attribution shown is process-level (pid+name), executable_path null where unavailable |
| AT-15 unreachable host: bounded probe + failure + next time | LIVE | Sandbox config with `192.0.2.1`: status `timeout`, duration 3077 ms (< deadline), `consecutive_failures`, `next_probe_at` ≈ +30 min backoff (`ssh-probe.json`) |
| AT-16 no interactive prompt / unlimited retry / auto host-key accept | LIVE+UNIT | Probe uses `BatchMode=yes`, `ConnectTimeout=3`, `ConnectionAttempts=1`, `StrictHostKeyChecking=yes`, stdin null (`connectivity/probe.rs`); live runs produced `timeout`/`dns_failure` only; signature classification unit-tested (`classifies_known_signatures`) |
| AT-17 Windows/WSL canonical separation + degraded host ref | LIVE | `wsl-disk.json`: guest ext4 volumes separate from `wsl_host.volumes` (NTFS C:/D:), VHDX backing `correlated: true`; `wsl-host-unavailable.json`: `RES_WINDOWS_EXE=/nonexistent` → `wsl_host.status=unavailable` + `HOST_CAPACITY_UNKNOWN` finding, command still succeeds; unit `wsl::tests::*` |

## Plugin & notification

| AT | Result | Evidence |
| --- | --- | --- |
| AT-18 session start delivers summary without CLI request | LIVE | `hook-sessionstart.json`: `hookSpecificOutput.additionalContext` with platform/disk/mem/cpu/ssh + findings |
| AT-19 unchanged state → no repeated identical notifications | LIVE+UNIT | 20 `UserPromptSubmit` events for one session → 0 stdout lines; `plugin::tests::within_interval_stays_silent`, `new_and_escalated_findings_notify` |
| AT-20 warning→critical transition notifies with target | UNIT | `plugin::tests::new_and_escalated_findings_notify` (severity rank rise path); live transition not fabricated (disk is warning-level on this host) |
| AT-21 hook never measures/scans/probes | LIVE | `last_success_at` for all 4 categories byte-identical before/after ~25 hook invocations; hook code path calls only `build_context` (pure read) |
| AT-22 retention GC + ephemeral TTL GC | LIVE+UNIT | `refresh.json` maintenance: `retention removed 2 rows`; planted 25 h-old file in `ephemeral/` removed on next hook write; `plugin::tests::gc_removes_old_files`, `storage::retention::tests::retention_keeps_latest_and_drops_old` |

## Safety & lifecycle

| AT | Result | Evidence |
| --- | --- | --- |
| AT-23 mid-write crash → no partial publish, DB usable | UNIT | `commit_batch_is_atomic_and_visible`, `storage::tests::corrupt_file_is_reported`, `query_open_missing_db_fails`; live kill-during-write not executed |
| AT-24 write-capacity failure reported, reads still work | UNIT | `failsafe_drops_bulk_rows_keeps_state`, `capacity::tests::report_counts_files_and_flags_failsafe_boundary`; live SQLITE_FULL not reproduced (would require filling the disk) |
| AT-25 no secrets in DB / agent context | LIVE | Fresh `RES_DATA_DIR` full collect with `RES_SECRET_MARKER_XYZZY` env var → byte scan of `resources.sqlite3` finds no marker, no `cmdline`/`command_line` strings; schema stores no env/cmdline columns (`storage/model.rs`) |
| AT-26 dev commands unaffected when res absent/uninstalled | LIVE | `uninstall.txt`: task deleted, data+config kept; `cargo`/shell workflow unaffected (res is never in the command path); re-`setup` restored registration |
| AT-27 repeated `res setup` is idempotent | LIVE | `setup-1.txt`/`setup-2.txt` identical: same task, same schema v3, no duplicate registration or measurement |
| AT-28 no external file deletion / process stop / git ops | UNIT+DESIGN | No such code paths exist in collectors/plugin (read+own-DB-write only); diagnostics suggest `res` read commands only (`cli` fields), never action commands |
| AT-29 resource-efficiency skill selects appropriate improvement | PARTIAL | Skill shipped via aude-skills PR #221 (merged to `release-0-14-2`); real-use evaluation with concrete large paths deferred — see `practicality-eval.md` |
| AT-30 representative operation within budgets | PARTIAL | See `cumulative-cost.md`; multi-agent (5/10/20) live session not reproduced — hook path is measurement-free by construction (AT-21) |

## Supplementary

| Item | Result | Evidence |
| --- | --- | --- |
| `query_only` read connection rejects writes (R1/AT-31) | UNIT | `storage::tests::query_connection_rejects_writes`; WAL-absent open covered by query-side connection tests |
| `reused_fresh` within min interval, distinct actions (R6/AT-32) | LIVE | Two consecutive `refresh system` → `action: reused_fresh`, exit 0; `refresh.json` shows `executed` vs `reused_fresh` distinction |
| CPU sustained-high gap suppression (R9) | UNIT | `diagnostics::tests::cpu_sustained_high_suppressed_by_gap` (+ `_needs_all_above_threshold`, `_suppressed_by_stale_point`, `_fires_on_three_fresh_close_points`) |
| Scheduled runs show no console window (R8, Phase 6) | LIVE | Task action is `wscript …\run-hidden.vbs` (`setup-1.txt`); P0-08 evidence `docs/verification/phase0/P0-08-review-failure-modes.md` |

## Not executed in this session (explicit gaps)

- 24 h continuous soak — replaced by representative-window measurement
  in `cumulative-cost.md` plus the live DB's accumulated history.
- Live agent sessions at 5/10/20 concurrent agents — substituted by the
  measurement-free hook design proof (AT-21) and dedup tests (AT-19).
- Real SSH authentication/host-key failure against a live server —
  classification unit-tested; live probes covered timeout/DNS only.
- macOS — outside the initial target (Windows 11 / WSL2 per spec §4).
- AT-29 end-to-end skill use — pending real usage after the skill
  reaches a released aude-skills version and is installed in a project.
