//! The console program for AI agents and scripts. The app itself (`main.rs`) is a program with
//! windows: terminals don't wait for one, and what it prints gets lost.

fn main() -> std::process::ExitCode {
    snapter_lib::run_cli()
}
