//! Standalone Zero-Knowledge E2EE Team Sync & Real-Time WebSocket server for Gema Terminal.

pub mod auth;
pub mod config;
pub mod db;
pub mod routes;
pub mod share_hub;
pub mod ws_hub;

use tokio::net::TcpListener;

use crate::routes::{build_router, AppState};

pub async fn serve(listener: TcpListener, state: AppState) -> std::io::Result<()> {
    let app = build_router(state);
    axum::serve(listener, app).await
}
