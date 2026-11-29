//! CLI surface: public command names, shared options, and argument types.
//!
//! Contract: `docs/specs/cli.md` (REQ-CLI-01..06).

use std::time::Duration;

use clap::{Args, Parser, Subcommand, ValueEnum};

#[derive(Parser)]
#[command(
    name = "res",
    version,
    about = "Device Resource Utility - local-first device resource measurement and efficiency CLI"
)]
pub struct Cli {
    /// Emit machine-readable JSON on stdout.
    #[arg(long, global = true)]
    pub json: bool,

    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand)]
pub enum Command {
    /// Show overall device resource status and findings.
    Status,
    /// Show disk usage, volumes, and storage inventory detail.
    Disk(DiskArgs),
    /// Show CPU usage and history.
    Cpu(CpuArgs),
    /// Show memory usage and history.
    Memory(MemoryArgs),
    /// List processes with CPU/memory usage.
    Processes(ProcessesArgs),
    /// List listening ports and owners.
    Ports(PortsArgs),
    /// Show network interface counters and transfer volume.
    Network(NetworkArgs),
    /// Show SSH host reachability status.
    Ssh(SshArgs),
    /// Render the agent/human context summary.
    Context(ContextArgs),
    /// Explicitly trigger observation for a category.
    Refresh(RefreshArgs),
    /// Inspect installation and observation health (no side effects).
    Doctor,
    /// Initialize settings, data area, scheduler registration.
    Setup,
    /// Remove scheduler registration; keep data by default.
    Uninstall(UninstallArgs),
    /// Internal entry point invoked by agent-runtime hooks.
    Hook(HookArgs),
    /// Internal entry point invoked by the OS scheduler.
    Collect(CollectArgs),
}

#[derive(Args)]
pub struct DiskArgs {
    /// Show only the top N entries of the storage inventory.
    #[arg(long)]
    pub top: Option<usize>,
    /// Restrict to a single volume or inventory root.
    #[arg(long)]
    pub volume: Option<String>,
    /// Limit history to the given duration (e.g. 24h, 7d).
    #[arg(long, value_parser = parse_duration)]
    pub since: Option<Duration>,
}

#[derive(Args)]
pub struct CpuArgs {
    #[arg(long, value_parser = parse_duration)]
    pub since: Option<Duration>,
}

#[derive(Args)]
pub struct MemoryArgs {
    #[arg(long, value_parser = parse_duration)]
    pub since: Option<Duration>,
}

#[derive(Args)]
pub struct ProcessesArgs {
    /// Sort key: cpu or memory.
    #[arg(long, value_parser = ["cpu", "memory"])]
    pub sort: Option<String>,
    /// Show only the top N processes.
    #[arg(long)]
    pub top: Option<usize>,
    /// Show only this PID.
    #[arg(long)]
    pub pid: Option<u32>,
}

#[derive(Args)]
pub struct PortsArgs {
    /// Filter to a single local port.
    #[arg(long)]
    pub port: Option<u16>,
}

#[derive(Args)]
pub struct NetworkArgs {
    #[arg(long, value_parser = parse_duration)]
    pub since: Option<Duration>,
}

#[derive(Args)]
pub struct SshArgs {
    /// Restrict to a single configured host.
    #[arg(long)]
    pub host: Option<String>,
}

#[derive(Args)]
pub struct ContextArgs {}

#[derive(Args)]
pub struct UninstallArgs {
    /// Also delete the data directory (state DB, locks, ephemeral state).
    /// The config file is always kept.
    #[arg(long)]
    pub delete_data: bool,
}

#[derive(Args)]
pub struct RefreshArgs {
    /// Category to refresh; defaults to `system`.
    #[arg(value_enum)]
    pub category: Option<CollectionCategory>,
}

#[derive(Args)]
pub struct CollectArgs {
    /// Restrict collection to a single category; default runs all due categories.
    #[arg(value_enum)]
    pub category: Option<CollectionCategory>,
}

#[derive(Args)]
pub struct HookArgs {
    /// Runtime adapter: claude-code | codex | plain.
    #[arg(value_parser = ["claude-code", "codex", "plain"])]
    pub runtime: String,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum CollectionCategory {
    System,
    Runtime,
    Inventory,
    Connectivity,
    /// `refresh` only: run every enabled category.
    All,
}

/// Parse durations such as `90s`, `10m`, `1h`, `7d`, or compounds like `1h30m`.
pub fn parse_duration(input: &str) -> Result<Duration, String> {
    let mut total = Duration::ZERO;
    let mut rest = input;
    if rest.is_empty() {
        return Err("empty duration".to_string());
    }
    while !rest.is_empty() {
        let digits = rest
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(rest.len());
        if digits == 0 {
            return Err(format!("invalid duration: {input}"));
        }
        let value: u64 = rest[..digits]
            .parse()
            .map_err(|_| format!("invalid duration: {input}"))?;
        rest = &rest[digits..];
        let unit_len = rest
            .find(|c: char| c.is_ascii_digit())
            .unwrap_or(rest.len());
        let (unit, tail) = rest.split_at(unit_len);
        let secs = match unit {
            "s" => value,
            "m" => value * 60,
            "h" => value * 3600,
            "d" => value * 86_400,
            _ => return Err(format!("unknown duration unit in: {input}")),
        };
        total += Duration::from_secs(secs);
        rest = tail;
    }
    Ok(total)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duration_parsing() {
        assert_eq!(parse_duration("90s").unwrap(), Duration::from_secs(90));
        assert_eq!(parse_duration("10m").unwrap(), Duration::from_secs(600));
        assert_eq!(parse_duration("7d").unwrap(), Duration::from_secs(604_800));
        assert_eq!(parse_duration("1h30m").unwrap(), Duration::from_secs(5400));
        assert!(parse_duration("").is_err());
        assert!(parse_duration("10x").is_err());
        assert!(parse_duration("m").is_err());
    }
}
