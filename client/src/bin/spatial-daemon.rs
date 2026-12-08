use std::env;

use anyhow::Result;
use client::{DEFAULT_SOCKET_PATH, abstract_socket_path, daemon, init_tracing};

#[tokio::main]
async fn main() -> Result<()> {
    let name = env::args()
        .nth(1)
        .or_else(|| env::var("SPATIAL_DAEMON_SOCKET").ok())
        .unwrap_or_else(|| DEFAULT_SOCKET_PATH.to_owned());
    let socket = abstract_socket_path(&name);

    init_tracing();

    tracing::info!(
        "spatial daemon listening on abstract socket {}",
        name.trim_start_matches('\0')
    );
    daemon::serve(socket).await?;

    Ok(())
}
