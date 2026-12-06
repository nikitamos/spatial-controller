"""Spatial controller gRPC client."""

from .client import DEFAULT_SOCKET_PATH, SpatialClient, default_socket_path, socket_target

__all__ = [
    "DEFAULT_SOCKET_PATH",
    "SpatialClient",
    "default_socket_path",
    "socket_target",
]
