#!/usr/bin/env python3
"""Generate Python gRPC stubs from ``contracts/daemon.proto``.

The generated modules live in ``src/spatial_blender/proto`` and are imported as
``spatial_blender.proto.daemon_pb2`` / ``spatial_blender.proto.daemon_pb2_grpc``.
"""

from __future__ import annotations

import subprocess
import sys
from pathlib import Path

import grpc_tools

PROJECT_DIR = Path(__file__).resolve().parents[1]
REPO_DIR = PROJECT_DIR.parent
PROTO_FILE = REPO_DIR / "contracts" / "daemon.proto"
OUTPUT_DIR = PROJECT_DIR / "src" / "spatial_blender" / "proto"
GRPC_INCLUDE = Path(grpc_tools.__file__).resolve().parent / "_proto"


def main() -> int:
    OUTPUT_DIR.mkdir(parents=True, exist_ok=True)

    command = [
        sys.executable,
        "-m",
        "grpc_tools.protoc",
        f"-I{PROTO_FILE.parent}",
        f"-I{GRPC_INCLUDE}",
        f"--python_out={OUTPUT_DIR}",
        f"--grpc_python_out={OUTPUT_DIR}",
        str(PROTO_FILE),
    ]
    subprocess.run(command, check=True)

    # ``grpc_tools`` emits a top-level import, which breaks when the generated
    # module is imported as part of the ``spatial_blender.proto`` package.
    grpc_module = OUTPUT_DIR / "daemon_pb2_grpc.py"
    source = grpc_module.read_text()
    source = source.replace(
        "import daemon_pb2 as daemon__pb2",
        "from . import daemon_pb2 as daemon__pb2",
    )
    grpc_module.write_text(source)

    (OUTPUT_DIR / "__init__.py").write_text(
        '"""Generated gRPC/protobuf modules for the Spatial daemon."""\n'
    )

    print(f"Generated Python stubs in {OUTPUT_DIR}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
