mod api;
mod calibration;
mod capability;
mod cli;
mod experiment;
mod input;
mod invariant;
mod observation;
mod paired;
mod presentation;
mod query;
mod recording;
mod rpc;
mod traffic;
mod world;

fn main() -> std::process::ExitCode {
    cli::main()
}
