use clap::Parser;
use res::cli::{Cli, Command};
use res::collector::{self, Trigger};
use res::output::{AppResult, ExitCode, Failure};

fn main() {
    let cli = Cli::parse();
    match run(cli) {
        Ok(code) => std::process::exit(code.code()),
        Err(f) => {
            eprintln!("res: {}", f.message);
            std::process::exit(f.code.code());
        }
    }
}

fn run(cli: Cli) -> AppResult<ExitCode> {
    match cli.command {
        Command::Collect(args) => {
            collector::run_command(cli.json, args.category, Trigger::Scheduled)
        }
        Command::Refresh(args) => collector::run_command(
            cli.json,
            // REQ-CLI-03: unspecified refresh targets the light `system`.
            args.category.or(Some(res::cli::CollectionCategory::System)),
            Trigger::Manual,
        ),
        Command::Status => res::commands::run_status(cli.json),
        Command::Disk(args) => res::commands::run_disk(cli.json, &args),
        Command::Cpu(args) => res::commands::run_cpu(cli.json, &args),
        Command::Memory(args) => res::commands::run_memory(cli.json, &args),
        Command::Processes(args) => res::commands::run_processes(cli.json, &args),
        Command::Ports(args) => res::commands::run_ports(cli.json, &args),
        Command::Network(args) => res::commands::run_network(cli.json, &args),
        Command::Ssh(args) => res::commands::run_ssh(cli.json, &args),
        Command::Context(_) => res::commands::run_context(cli.json),
        _ => Err(Failure::runtime("command is not implemented yet")),
    }
}
