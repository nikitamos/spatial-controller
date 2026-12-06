//! End-to-end test of the mock daemon over a Unix domain socket.

use std::time::Duration;

use client::grpc::contracts::spatial_controller_daemon_client::SpatialControllerDaemonClient;
use hyper_util::rt::TokioIo;
use tokio::net::UnixStream;
use tonic::transport::{Endpoint, Uri};
use tower::service_fn;

#[tokio::test]
async fn mock_daemon_serves_requests() {
    let dir = std::env::temp_dir().join(format!("spatial-mock-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    let socket = dir.join("daemon.sock");

    let server = tokio::spawn({
        let socket = socket.clone();
        async move { client::mock::serve(socket).await }
    });

    // Wait for the listener to come up.
    for _ in 0..100 {
        if socket.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    let connect_path = socket.clone();
    let channel = Endpoint::try_from("http://[::]:50051")
        .expect("valid endpoint")
        .connect_with_connector(service_fn(move |_: Uri| {
            let path = connect_path.clone();
            async move { UnixStream::connect(path).await.map(TokioIo::new) }
        }))
        .await
        .expect("connect to mock daemon");

    let mut client = SpatialControllerDaemonClient::new(channel);

    let last_log = client
        .last_log(())
        .await
        .expect("LastLog succeeds")
        .into_inner();
    assert_eq!(last_log.origin, "mock-daemon");

    let mut rotations = client
        .raw_rotations(())
        .await
        .expect("RawRotations succeeds")
        .into_inner();
    let rotation = rotations
        .message()
        .await
        .expect("stream item")
        .expect("rotation message");
    assert_eq!(rotation.raw_y, rotation.raw_x.wrapping_mul(2));

    server.abort();
    let _ = std::fs::remove_dir_all(&dir);
}
