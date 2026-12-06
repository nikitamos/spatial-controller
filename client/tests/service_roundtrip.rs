//! End-to-end test of the live service event bus over a Unix domain socket.

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use client::{
    grpc::contracts::{
        LogFilter, LogSeverity, RawPosition, RawRotation,
        spatial_controller_daemon_client::SpatialControllerDaemonClient,
    },
    service::{DaemonState, Event, SpatialService},
};
use hyper_util::rt::TokioIo;
use tokio::{net::UnixStream, sync::oneshot};
use tonic::transport::{Channel, Endpoint, Uri};
use tower::service_fn;

#[tokio::test]
async fn service_streams_published_events() {
    let dir = std::env::temp_dir().join(format!("spatial-service-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    let socket = dir.join("daemon.sock");

    let state = DaemonState::new();
    let service = SpatialService::new(state.clone());

    let (ready_tx, ready_rx) = oneshot::channel();
    let server = tokio::spawn({
        let socket = socket.clone();
        async move {
            ready_tx.send(()).ok();
            client::service::serve(socket, service).await
        }
    });

    ready_rx.await.expect("server task started");
    wait_for_socket(&socket).await;
    let mut client = connect(&socket).await;

    let last_log = client
        .last_log(())
        .await
        .expect("LastLog succeeds")
        .into_inner();
    assert_eq!(last_log.origin, "host-daemon");

    let mut rotations = client
        .raw_rotations(())
        .await
        .expect("RawRotations succeeds")
        .into_inner();
    state.publish(Event::Rotation(RawRotation {
        raw_x: 1,
        raw_y: 2,
        raw_z: 3,
    }));
    let rotation = rotations
        .message()
        .await
        .expect("stream item")
        .expect("rotation message");
    assert_eq!(rotation.raw_x, 1);
    assert_eq!(rotation.raw_y, 2);
    assert_eq!(rotation.raw_z, 3);

    let mut positions = client
        .raw_positions(())
        .await
        .expect("RawPositions succeeds")
        .into_inner();
    state.publish(Event::Position(RawPosition {
        raw_x: 4,
        raw_y: 5,
        raw_z: 6,
    }));
    let position = positions
        .message()
        .await
        .expect("stream item")
        .expect("position message");
    assert_eq!(position.raw_x, 4);
    assert_eq!(position.raw_y, 5);
    assert_eq!(position.raw_z, 6);

    let mut logs = client
        .watch_logs(LogFilter {
            min_severity: LogSeverity::Warning as i32,
        })
        .await
        .expect("WatchLogs succeeds")
        .into_inner();
    state.log(LogSeverity::Info, "hidden info");
    state.log(LogSeverity::Warning, "visible warning");
    let log = logs
        .message()
        .await
        .expect("stream item")
        .expect("log message");
    assert_eq!(log.content, "visible warning");
    assert_eq!(log.severity, LogSeverity::Warning as i32);

    server.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

async fn connect(socket: &Path) -> SpatialControllerDaemonClient<Channel> {
    let connect_path = socket.to_path_buf();
    let channel = Endpoint::try_from("http://[::]:50051")
        .expect("valid endpoint")
        .connect_with_connector(service_fn(move |_: Uri| {
            let path = connect_path.clone();
            async move { UnixStream::connect(path).await.map(TokioIo::new) }
        }))
        .await
        .expect("connect to service");

    SpatialControllerDaemonClient::new(channel)
}

async fn wait_for_socket(socket: &PathBuf) {
    for _ in 0..100 {
        if socket.exists() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    panic!("socket was not created: {}", socket.display());
}
