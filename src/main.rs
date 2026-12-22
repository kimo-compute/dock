//! lanserve entry point: CLI parsing, startup, banner, signal handling.

use clap::Parser;
use lanserve::cli::Cli;
use lanserve::config::Config;
use lanserve::error::ServeError;
use lanserve::handler::ServiceState;
use lanserve::logging;
use lanserve::network;
use lanserve::server;

#[tokio::main]
async fn main() {
    let cli = Cli::parse();
    logging::init(cli.verbosity());

    match run(cli).await {
        Ok(()) => {}
        Err(e) => {
            eprintln!("lanserve: {e}");
            std::process::exit(e.exit_code());
        }
    }
}

async fn run(cli: Cli) -> Result<(), ServeError> {
    let config = Config::from_cli(&cli)?;

    // Bind first so a port conflict surfaces before the banner.
    let listener = server::bind(&config.bind_addr()).await?;
    let local = listener.local_addr().map_err(ServeError::Io)?;

    network::print_banner(&config.root.display().to_string(), &config.host, local);

    let state = ServiceState::new(config);
    server::run(state, listener, network::shutdown_signal()).await
}
