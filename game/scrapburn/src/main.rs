#![forbid(unsafe_code)]
//! Scrapburn: drive the gray-box loop.

mod app;
mod garage;
#[cfg(target_os = "linux")]
mod idle;
mod tailcat;

use std::process::ExitCode;

fn main() -> ExitCode {
    env_logger::Builder::from_env(
        env_logger::Env::default().default_filter_or("info,wgpu_core=warn,wgpu_hal=warn,naga=warn"),
    )
    .init();
    let _release_lease = match scrapburn::update::launch_installed() {
        Ok(scrapburn::update::Launch::Forwarded(status)) => {
            return ExitCode::from(status.code().unwrap_or(1) as u8);
        }
        Ok(scrapburn::update::Launch::Run(lease)) => lease,
        Err(e) => {
            eprintln!("opening the installed release: {e}");
            return ExitCode::FAILURE;
        }
    };
    let args = match scrapburn::args::parse(
        std::env::args().skip(1),
        std::env::var("RIVET_ADAPTER").ok(),
    ) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };
    match app::run(args) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("error: {e:#}");
            ExitCode::FAILURE
        }
    }
}
