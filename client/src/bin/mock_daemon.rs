use std::{env, path::PathBuf};

use anyhow::Result;
use client::{
    init_tracing,
    mock::{DEFAULT_SOCKET_PATH, serve},
};

#[tokio::main]
async fn main() -> Result<()> {
    let socket = env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(DEFAULT_SOCKET_PATH));

    init_tracing();

    tracing::info!("mock daemon listening on {}", socket.display());
    serve(socket).await?;

    Ok(())
}
