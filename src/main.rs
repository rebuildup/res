use clap::Parser;

#[derive(Parser)]
#[command(
    name = "res",
    version,
    about = "Device Resource Utility - local-first device resource measurement and efficiency CLI"
)]
struct Cli {}

fn main() {
    Cli::parse();
}
