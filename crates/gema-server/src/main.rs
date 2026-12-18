use gema_server::auth::AuthRateLimiter;
use gema_server::config::ServerConfig;
use gema_server::db::ServerDb;
use gema_server::routes::{build_router, AppState};
use gema_server::share_hub::ShareHub;
use gema_server::ws_hub::WsHub;
use tokio::net::TcpListener;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::fmt().with_env_filter(filter).init();

    let cfg = ServerConfig::from_env();
    let db = match ServerDb::open_file(&cfg.db_path) {
        Ok(db) => db,
        Err(err) => {
            tracing::error!(error = %err, db_path = %cfg.db_path.display(), "failed to open database");
            std::process::exit(1);
        }
    };

    let listener = match TcpListener::bind(&cfg.bind_addr).await {
        Ok(l) => l,
        Err(err) => {
            tracing::error!(error = %err, bind = %cfg.bind_addr, "failed to bind TCP listener");
            std::process::exit(1);
        }
    };

    tracing::info!(
        bind = %cfg.bind_addr,
        db = %cfg.db_path.display(),
        "gema-server listening"
    );

    let state = AppState {
        rate_limiter: AuthRateLimiter::new(cfg.auth_rate_limit_per_min),
        config: cfg,
        db,
        ws_hub: WsHub::new(),
        share_hub: ShareHub::new(),
    };
    let app = build_router(state);

    if let Err(err) = axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await
    {
        tracing::error!(error = %err, "server exited with error");
        std::process::exit(1);
    }
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            sig.recv().await;
        } else {
            std::future::pending::<()>().await;
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {}
        _ = terminate => {}
    }
    tracing::info!("shutdown signal received, stopping gema-server gracefully");
}
