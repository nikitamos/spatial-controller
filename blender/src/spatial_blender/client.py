"""Python client for the Spatial controller gRPC daemon."""

from __future__ import annotations

import os
from collections.abc import Iterator
from types import TracebackType

import grpc
from google.protobuf import empty_pb2

from .proto import daemon_pb2, daemon_pb2_grpc

DEFAULT_SOCKET_PATH = "spatial-daemon"

#: Environment variable consulted when no explicit socket path is provided.
SOCKET_ENV_VAR = "SPATIAL_DAEMON_SOCKET"


def socket_target(socket_path: str) -> str:
    """Convert an abstract socket name into a gRPC target string."""

    if socket_path.startswith(("unix:", "unix-abstract:", "http:")):
        return socket_path

    return f"unix-abstract:{socket_path}"


class SpatialClient:
    """Blocking client for :class:`SpatialControllerDaemon`."""

    def __init__(
        self,
        socket_path: str | None = None,
        *,
        channel: grpc.Channel | None = None,
    ) -> None:
        self._owns_channel = channel is None
        if channel is None:
            if socket_path is None:
                socket_path = os.environ.get(SOCKET_ENV_VAR) or DEFAULT_SOCKET_PATH
            channel = grpc.insecure_channel(
                socket_target(socket_path),
                options=(("grpc.default_authority", "localhost"),),
            )
        self._channel = channel
        self._stub = daemon_pb2_grpc.SpatialControllerDaemonStub(channel)

    def close(self) -> None:
        if self._owns_channel:
            self._channel.close()

    def __enter__(self) -> SpatialClient:
        return self

    def __exit__(
        self,
        exc_type: type[BaseException] | None,
        exc_value: BaseException | None,
        traceback: TracebackType | None,
    ) -> None:
        self.close()

    def wait_ready(self, timeout: float = 5.0) -> None:
        grpc.channel_ready_future(self._channel).result(timeout=timeout)

    def last_log(self, timeout: float = 5.0) -> daemon_pb2.LogEntry:
        return self._stub.LastLog(empty_pb2.Empty(), timeout=timeout)

    def watch_logs(
        self,
        min_severity: int = daemon_pb2.LOG_SEVERITY_TRACE,
        timeout: float = 5.0,
    ) -> Iterator[daemon_pb2.LogEntry]:
        request = daemon_pb2.LogFilter(min_severity=min_severity)
        return self._stub.WatchLogs(request, timeout=timeout)

    def raw_rotations(self, timeout: float = 5.0) -> Iterator[daemon_pb2.RawRotation]:
        return self._stub.RawRotations(empty_pb2.Empty(), timeout=timeout)

    def raw_positions(self, timeout: float = 5.0) -> Iterator[daemon_pb2.RawPosition]:
        return self._stub.RawPositions(empty_pb2.Empty(), timeout=timeout)

    def rotation_magnetic_field(
        self, timeout: float | None = None
    ) -> Iterator[daemon_pb2.RotationMeasurement]:
        """Stream raw magnetic-field measurements from both sensors."""

        return self._stub.RotationMagneticField(empty_pb2.Empty(), timeout=timeout)

    def watch_position_health(
        self, timeout: float | None = None
    ) -> Iterator[daemon_pb2.PositionHealth]:
        """Stream position-module health updates."""

        return self._stub.WatchPositionHealth(empty_pb2.Empty(), timeout=timeout)

    def calibrate_orientation_module(
        self, timeout: float = 10.0
    ) -> daemon_pb2.CalibrationResult:
        """Run the orientation module calibration and wait for it to finish."""

        return self._stub.CalibrateOrientationModule(
            empty_pb2.Empty(), timeout=timeout
        )

    def calibrate_shift_module(
        self, timeout: float = 10.0
    ) -> daemon_pb2.CalibrationResult:
        """Run the shift module calibration and wait for it to finish."""

        return self._stub.CalibrateShiftModule(empty_pb2.Empty(), timeout=timeout)

    def upload_calibration_profile(
        self,
        profile: daemon_pb2.CalibrationProfile,
        timeout: float = 5.0,
    ) -> None:
        """Upload a calibration profile to the device and store it on the host."""

        self._stub.UploadCalibrationProfile(profile, timeout=timeout)

    def download_calibration_profile(
        self, timeout: float = 5.0
    ) -> daemon_pb2.CalibrationProfile:
        """Download the device's current calibration profile."""

        return self._stub.DownloadCalibrationProfile(empty_pb2.Empty(), timeout=timeout)

    def reset_device(self, timeout: float = 5.0) -> None:
        """Ask the device to reset."""

        self._stub.ResetDevice(empty_pb2.Empty(), timeout=timeout)
