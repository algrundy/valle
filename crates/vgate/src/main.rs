mod auth;
mod config;
mod error;
mod routes;
mod signing;
mod store;
mod tls;

use std::{path::PathBuf, sync::Arc};

use axum::{extract::DefaultBodyLimit, http::StatusCode};
use clap::{Parser, Subcommand};
use config::FileConfig;
use ed25519_dalek::SigningKey;
use store::SqliteStore;
use tower_http::{timeout::TimeoutLayer, trace::TraceLayer};

#[derive(Parser)]
#[command(
    name = "vgate",
    version,
    about = "Release registration gate for Virgil components"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Run the release-registration server.
    Serve {
        #[arg(long, env = "VGATE_CONFIG", default_value = "vgate.toml")]
        config: PathBuf,
    },
    /// Generate a new Ed25519 signing keypair. The secret half goes to
    /// whatever publishes releases (vactl's `--signing-secret-key`); the
    /// public half goes into vgate.toml under `[[trusted_signing_keys]]`.
    /// Neither half ever touches disk here — copy them out of the terminal.
    Keygen {
        /// Label to remind you which key this is; not written anywhere,
        /// just echoed back so you can paste it into both configs.
        #[arg(long, default_value = "development")]
        key_id: String,
    },
    /// Hash a bearer token with blake3 so it can be pasted into
    /// vgate.toml's `[[publishers]]` table without storing the raw token.
    HashToken { token: String },
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    match Cli::parse().command {
        Command::Serve { config } => serve(config).await,
        Command::Keygen { key_id } => {
            keygen(&key_id);
            Ok(())
        }
        Command::HashToken { token } => {
            println!("{}", auth::hash_token_for_config(&token));
            Ok(())
        }
    }
}

fn keygen(key_id: &str) {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use rand::rngs::OsRng;

    let signing_key = SigningKey::generate(&mut OsRng);
    let verifying_key = signing_key.verifying_key();

    println!("key_id = \"{key_id}\"");
    println!();
    println!(
        "# Give this to the publisher (vactl --signing-secret-key / VACT_SIGNING_SECRET_KEY)."
    );
    println!("# It is only ever shown here — vgate does not store or log secret keys.");
    println!(
        "secret_key_base64 = \"{}\"",
        STANDARD.encode(signing_key.to_bytes())
    );
    println!();
    println!("# Put this in vgate.toml under [[trusted_signing_keys]]:");
    println!(
        "public_key_base64 = \"{}\"",
        STANDARD.encode(verifying_key.to_bytes())
    );
}

async fn serve(config_path: PathBuf) -> anyhow::Result<()> {
    let file_config = FileConfig::load(&config_path).await?;

    let publisher_tokens = auth::PublisherTokens::load(&file_config.publishers)?;
    let trusted_signing_keys =
        signing::TrustedSigningKeys::load(&file_config.trusted_signing_keys)?;
    let store = SqliteStore::connect(&file_config.server.database_url).await?;

    let state = Arc::new(routes::AppState {
        store: Arc::new(store),
        publisher_tokens,
        trusted_signing_keys,
    });

    let timeout_middleware = TimeoutLayer::with_status_code(
        StatusCode::REQUEST_TIMEOUT,
        std::time::Duration::from_secs(file_config.server.request_timeout_seconds),
    );

    let app = routes::router(state)
        .layer(DefaultBodyLimit::max(file_config.server.max_body_bytes))
        .layer(TraceLayer::new_for_http())
        .layer(timeout_middleware);

    let bind_addr = file_config.server.bind;

    if file_config.server.allow_http {
        tracing::warn!(
            %bind_addr,
            "serving plaintext HTTP (server.allow_http = true) — this is only sane on a \
             loopback bind behind a TLS-terminating reverse proxy, or for local development"
        );
        let listener = tokio::net::TcpListener::bind(bind_addr).await?;
        axum::serve(listener, app)
            .with_graceful_shutdown(shutdown_signal())
            .await?;
    } else {
        let cert_path = file_config
            .server
            .tls_cert
            .as_ref()
            .expect("validated non-None when allow_http is false");
        let key_path = file_config
            .server
            .tls_key
            .as_ref()
            .expect("validated non-None when allow_http is false");
        let tls_config = tls::load(cert_path, key_path).await?;
        tracing::info!(%bind_addr, "serving TLS");
        axum_server::bind_rustls(bind_addr, tls_config)
            .serve(app.into_make_service())
            .await?;
    }

    Ok(())
}

async fn shutdown_signal() {
    let _ = tokio::signal::ctrl_c().await;
    tracing::info!("shutdown signal received");
}
