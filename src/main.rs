use clap::Parser;
use res::cli::{Cli, Command};
use res::collector::{self, Trigger};
use res::output::{AppResult, ExitCode};

fn main() {
    ensure_std_handles();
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
        Command::Setup => res::lifecycle::run_setup(cli.json),
        Command::Doctor => res::lifecycle::run_doctor(cli.json),
        Command::Uninstall(args) => res::lifecycle::run_uninstall(cli.json, args.delete_data),
        Command::Hook(args) => {
            let runtime = res::plugin::Runtime::parse(&args.runtime)
                .ok_or_else(|| res::output::Failure::runtime("unknown hook runtime"))?;
            res::plugin::run_hook(runtime);
            Ok(ExitCode::Ok)
        }
    }
}

/// When `res` is launched without a console (e.g. by the OS scheduler via
/// the hidden wscript wrapper), std handles may be missing or invalid and
/// `println!` would panic. Point them at NUL so headless runs are silent
/// no-ops instead of crashes (REQ-SEC-04 fault isolation).
#[cfg(target_os = "windows")]
fn ensure_std_handles() {
    use std::os::windows::io::AsRawHandle;

    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::System::Console::{
        GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, SetStdHandle,
    };

    unsafe {
        for std_id in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
            let h = GetStdHandle(std_id);
            if !h.is_null() && h != INVALID_HANDLE_VALUE {
                continue;
            }
            // No usable handle: NUL always exists, even without a console.
            if let Ok(f) = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open("NUL")
            {
                SetStdHandle(std_id, f.as_raw_handle() as _);
                // The process owns this handle for its lifetime.
                std::mem::forget(f);
            }
        }
    }
}

#[cfg(not(target_os = "windows"))]
fn ensure_std_handles() {}
