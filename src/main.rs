use clap::Parser;
use res::cli::Cli;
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
    let _ = (cli.json, cli.command);
    // Foundation issue (#6): the command surface and shared contracts exist;
    // command implementations land in their Work Unit issues.
    Err(Failure::runtime("command is not implemented yet"))
}
