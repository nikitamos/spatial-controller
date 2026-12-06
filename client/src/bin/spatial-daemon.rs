use std::{env, path::PathBuf};

use anyhow::Result;
use client::{DEFAULT_SOCKET_PATH, daemon};

#[tokio::main]
async fn main() -> Result<()> {
    let socket = env::args()
        .nth(1)
        .or_else(|| env::var("SPATIAL_DAEMON_SOCKET").ok())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(DEFAULT_SOCKET_PATH));

    eprintln!("spatial daemon listening on {}", socket.display());
    daemon::serve(socket).await?;

    Ok(())
}
