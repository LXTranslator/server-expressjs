use std::net::SocketAddr;
use std::process::ExitCode;
use std::time::Duration;

use lxtranslator_server::config::Config;
use lxtranslator_server::core::logger;
use lxtranslator_server::modules::auth::{challenges, oauth, tokens};
use lxtranslator_server::modules::{chat, usage};
use lxtranslator_server::state::{App, State};
use lxtranslator_server::{app, error, info, warn};
use tokio::net::TcpListener;
use tokio::signal::unix::{SignalKind, signal};

const PURGE_INTERVAL: Duration = Duration::from_secs(60 * 60);
const SHUTDOWN_LIMIT: Duration = Duration::from_secs(15);

#[tokio::main]
async fn main() -> ExitCode {
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            error!("The server failed to start.", { "message": message });
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<(), String> {
    let config = Config::from_env()?;
    logger::set_level(&config.log_level);
    let state = State::start(config).await?;
    let config = &state.config;

    let listener = TcpListener::bind((config.host.as_str(), config.port))
        .await
        .map_err(|error| format!("Port {} is not usable: {error}", config.port))?;
    info!("Server listening.", {
        "host": config.host, "port": config.port,
        "production": config.is_production, "dialect": state.db.dialect(),
    });
    if !config.is_production {
        warn!("Running with development defaults. Set PROD=true and provide real secrets before deploying.");
    }

    tokio::spawn(usage::service::flush_forever(state.clone()));
    tokio::spawn(chat::log::flush_forever(state.clone()));
    tokio::spawn(purge_forever(state.clone()));

    let service = app::router(state.clone()).into_make_service_with_connect_info::<SocketAddr>();
    axum::serve(listener, service).with_graceful_shutdown(stop_requested()).await.map_err(|error| error.to_string())?;

    state.jobs.stop().await;
    chat::log::flush(&state).await;
    usage::service::flush(&state).await;
    state.db.close().await;
    info!("Shutdown complete.");
    Ok(())
}

/// Resolves on SIGTERM or SIGINT. The process ends anyway if requests take too long to finish.
async fn stop_requested() {
    let mut terminate = signal(SignalKind::terminate()).expect("the signal handler installs");
    let name = tokio::select! {
        _ = terminate.recv() => "SIGTERM",
        _ = tokio::signal::ctrl_c() => "SIGINT",
    };
    info!("Shutdown signal received.", { "signal": name });
    tokio::spawn(async {
        tokio::time::sleep(SHUTDOWN_LIMIT).await;
        error!("Shutdown timed out; exiting.");
        std::process::exit(1);
    });
}

/// Clears out expired tokens every hour.
async fn purge_forever(app: App) {
    let mut timer = tokio::time::interval(PURGE_INTERVAL);
    loop {
        timer.tick().await;
        for (what, result) in [
            ("Token", tokens::purge_expired(&app).await),
            ("Challenge", challenges::purge_expired(&app).await),
            ("Provider state", oauth::purge_expired(&app).await),
        ] {
            if let Err(error) = result {
                error!(&format!("{what} purge failed."), { "message": error.to_string() });
            }
        }
    }
}
