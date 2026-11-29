# res — Device Resource Utility

Local-first CLI that measures and reports device resource usage and
efficiency for development workloads. Implemented in Rust.

`res` collects system, runtime-process, inventory, and connectivity
observations on a schedule into a local SQLite store, answers concrete
questions through read-only commands, emits bounded diagnostics, and
can inject a short state summary into supported agent runtimes via
hooks. It never deletes files, stops processes, or runs git operations.

Canonical requirements: `docs/requirements/spec.md`.
Command contracts: `docs/specs/`. Release verification:
`docs/verification/release/`.

## Install and operation

```bash
cargo install device-resource-utility   # crates.io; puts `res` on PATH
res setup                               # config + data dir + OS scheduler
res doctor                              # health check (read-only)
res status                              # per-category freshness/outcome
res context                             # agent-facing summary + findings
res uninstall                           # remove scheduler; keep data
```

The crates.io package is `device-resource-utility` (`res` is taken on
crates.io); it installs the `res` binary. Prebuilt binaries are also
attached to each GitHub Release. A repository clone is not required for
normal use — `cargo install --path .` is for development only.
See `docs/specs/distribution.md` for the distribution contract and
`docs/verification/release/distribution.md` for the
install/update/uninstall/plugin/dotfiles policy.

## Development

```bash
mise install
mise run check
```

See `AGENTS.md` for the agent contract and `docs/` for canonical
documents.
