"""Spatial controller Blender add-on.

The add-on consumes the daemon's ``RawRotations`` and ``RawPositions`` gRPC
streams and applies the motion to the selected objects. Rotation uses the
per-sample Euler increments from the orientation module; shifting uses the
absolute position from the shift (positioning) module, the same math as
``position-script.py``. It replaces the old raw-HID operators, which opened
the device directly and therefore bypassed the daemon.

Installation
------------

Symlink this package into Blender's add-ons directory, for example::

    ln -s "$PWD/blender/addon/spatial_controller" \
        "$HOME/.config/blender/5.3/scripts/addons/spatial_controller"

Then enable *Spatial Controller* in ``Edit > Preferences > Add-ons``.

The add-on finds the repository's ``blender/src`` and ``blender/.venv``
automatically when it is loaded through that symlink. If it was copied
somewhere else, set ``SPATIAL_BLENDER_SRC`` to the directory containing
``spatial_blender`` and ``SPATIAL_BLENDER_SITE_PACKAGES`` to a directory with
``grpcio`` and ``protobuf`` (normally ``blender/.venv/lib/pythonX.Y/site-packages``).
"""

import math
import os
import sys
from collections.abc import Iterator
from pathlib import Path

import bpy
from mathutils import Vector

bl_info = {
    "name": "Spatial Controller",
    "author": "Spatial contributors",
    "version": (0, 2, 0),
    "blender": (4, 2, 0),
    "location": "3D View > Sidebar > Spatial; Object menu",
    "description": (
        "Rotate and move selected objects with the Spatial 6-DoF controller"
    ),
    "category": "Object",
}

SOCKET_ENV_VAR = "SPATIAL_DAEMON_SOCKET"
DEFAULT_SOCKET = "spatial-daemon"

#: Matches the reference raw-HID operators. The accumulators in the background
#: readers keep samples that arrive between timer ticks.
POLL_INTERVAL = 0.1

#: Defaults from the reference position script: the full raw position range
#: corresponds to ~10 mm, scaled to ~30 cm in Blender, with Z inverted because
#: the firmware's Z increases when the handle is pressed down.
SHIFT_FULL_SCALE = 0.010
SHIFT_SENSITIVITY = 30.0


# ---------------------------------------------------------------------------
# Locate the Python client and its dependencies
# ---------------------------------------------------------------------------


def _add_path(path: Path) -> None:
    try:
        path = path.expanduser().resolve()
    except OSError:
        return
    if path.is_dir() and str(path) not in sys.path:
        # Append instead of prepend: Blender's own modules must keep winning.
        sys.path.append(str(path))


def _venv_site_packages(venv: Path) -> Iterator[Path]:
    """Yield site-packages directories from *venv*, best match first."""

    expected = f"python{sys.version_info.major}.{sys.version_info.minor}"
    candidates = list((venv / "lib").glob("python*/site-packages"))
    candidates.extend((venv / "Lib").glob("site-packages"))
    candidates.sort(key=lambda path: path.parent.name != expected)
    yield from candidates


def _bootstrap_dependencies() -> None:
    """Make the repository client and its venv dependencies importable."""

    env_src = os.environ.get("SPATIAL_BLENDER_SRC")
    if env_src:
        _add_path(Path(env_src))

    env_site = os.environ.get("SPATIAL_BLENDER_SITE_PACKAGES")
    if env_site:
        _add_path(Path(env_site))

    env_venv = os.environ.get("SPATIAL_BLENDER_VENV")
    if env_venv:
        for path in _venv_site_packages(Path(env_venv)):
            _add_path(path)

    addon_dir = Path(__file__).resolve().parent
    # .../blender/addon/spatial_controller -> .../blender
    blender_dir = addon_dir.parents[1]
    src = blender_dir / "src"
    if (src / "spatial_blender").is_dir():
        _add_path(src)
    for path in _venv_site_packages(blender_dir / ".venv"):
        _add_path(path)


_bootstrap_dependencies()


def _load_rotation_stream():
    """Return ``(RotationStream, error)`` without breaking add-on startup."""

    try:
        from spatial_blender.rotation import RotationStream
    except Exception as exc:  # noqa: BLE001 - shown in the UI
        return None, (
            f"Cannot import the Spatial daemon client: "
            f"{type(exc).__name__}: {exc}. "
            "Run 'cd blender && uv sync', then reload the add-on."
        )
    return RotationStream, None


def _load_position_stream():
    """Return ``((PositionStream, position_offset), error)``."""

    try:
        from spatial_blender.position import PositionStream, position_offset
    except Exception as exc:  # noqa: BLE001 - shown in the UI
        return None, (
            f"Cannot import the Spatial daemon client: "
            f"{type(exc).__name__}: {exc}. "
            "Run 'cd blender && uv sync', then reload the add-on."
        )
    return (PositionStream, position_offset), None


# ---------------------------------------------------------------------------
# State shared with the sidebar panel
# ---------------------------------------------------------------------------

_status = {
    "rotation": {"running": False, "detail": "Idle", "error": False},
    "shift": {"running": False, "detail": "Idle", "error": False},
}


def _status_for(kind: str) -> dict:
    return _status[kind]


def _set_status(kind: str, detail: str, *, error: bool = False) -> None:
    _status[kind]["detail"] = detail
    _status[kind]["error"] = error


def _preferences(context):
    addon = context.preferences.addons.get(__package__)
    return addon.preferences if addon is not None else None


def _tag_view3d_redraw(context) -> None:
    """Force every 3D View to redraw on the next UI tick."""

    screen = getattr(context, "screen", None)
    if screen is None:
        return
    for area in screen.areas:
        if area.type == "VIEW_3D":
            area.tag_redraw()


# ---------------------------------------------------------------------------
# Rotation helpers
# ---------------------------------------------------------------------------


def apply_rotation(
    objects, dx: float, dy: float, dz: float, sensitivity: float = 1.0
) -> int:
    """Apply local X/Y/Z increments, in degrees, to *objects*.

    ``Euler.rotate_axis`` is used in the same X, Y, Z order as the reference
    raw-HID operator. Objects in quaternion or axis-angle mode are converted to
    XYZ because that is the mode the reference operator edits.
    """

    if sensitivity == 0.0 or not (dx or dy or dz):
        return 0

    rx = math.radians(dx * sensitivity)
    ry = math.radians(dy * sensitivity)
    rz = math.radians(dz * sensitivity)

    updated = 0
    for obj in objects:
        if not hasattr(obj, "rotation_euler"):
            continue
        if obj.rotation_mode in {"QUATERNION", "AXIS_ANGLE"}:
            obj.rotation_mode = "XYZ"

        euler = obj.rotation_euler.copy()
        euler.rotate_axis("X", rx)
        euler.rotate_axis("Y", ry)
        euler.rotate_axis("Z", rz)
        obj.rotation_euler = euler
        obj.update_tag()
        updated += 1

    return updated


# ---------------------------------------------------------------------------
# Preferences
# ---------------------------------------------------------------------------


class SpatialAddonPreferences(bpy.types.AddonPreferences):
    bl_idname = __package__

    socket_name: bpy.props.StringProperty(
        name="Daemon Socket",
        description="Abstract Unix socket name used by the Spatial daemon",
        default=os.environ.get(SOCKET_ENV_VAR, DEFAULT_SOCKET),
    )
    sensitivity: bpy.props.FloatProperty(
        name="Sensitivity",
        description="Multiplier applied to the rotation increments from the device",
        default=1.0,
        min=0.0,
        soft_max=10.0,
    )
    connect_timeout: bpy.props.FloatProperty(
        name="Connect Timeout",
        description="Seconds to wait for the daemon before reporting an error",
        default=5.0,
        min=0.1,
        max=60.0,
    )
    shift_full_scale: bpy.props.FloatProperty(
        name="Shift Full Scale",
        description=(
            "Displacement in meters represented by the full position range"
        ),
        default=SHIFT_FULL_SCALE,
        min=0.0,
        soft_max=0.1,
        precision=4,
        subtype="DISTANCE",
    )
    shift_sensitivity: bpy.props.FloatProperty(
        name="Shift Sensitivity",
        description="Multiplier applied to the position displacement",
        default=SHIFT_SENSITIVITY,
        min=0.0,
        soft_max=100.0,
    )
    shift_invert_z: bpy.props.BoolProperty(
        name="Invert Shift Z",
        description=(
            "Invert Z so pressing the handle moves objects down, as in "
            "position-script.py"
        ),
        default=True,
    )

    def draw(self, context):
        layout = self.layout
        layout.label(text="The daemon socket is an abstract Unix name, not a path.")
        layout.prop(self, "socket_name")
        layout.prop(self, "sensitivity")
        layout.prop(self, "connect_timeout")
        box = layout.box()
        box.label(text="Shift / position")
        box.prop(self, "shift_full_scale")
        box.prop(self, "shift_sensitivity")
        box.prop(self, "shift_invert_z")


# ---------------------------------------------------------------------------
# Modal operator
# ---------------------------------------------------------------------------


class OBJECT_OT_spatial_rotate(bpy.types.Operator):
    """Rotate selected objects from the Spatial daemon's rotation stream."""

    bl_idname = "object.spatial_rotate"
    bl_label = "Spatial Controller Rotate"
    bl_description = "Rotate the selected objects using the Spatial controller"
    bl_options = {"REGISTER"}

    _timer = None
    _stream = None
    _connected_reported = False

    def execute(self, context):
        if _status_for("rotation")["running"]:
            self.report({"WARNING"}, "Spatial rotation is already running")
            return {"CANCELLED"}

        RotationStream, error = _load_rotation_stream()
        if RotationStream is None:
            self.report({"ERROR"}, error)
            _set_status("rotation", error, error=True)
            return {"CANCELLED"}

        if context.window is None:
            self.report({"ERROR"}, "Spatial rotation needs a Blender window")
            return {"CANCELLED"}

        targets = list(context.selected_objects)
        if not targets:
            self.report({"ERROR"}, "No objects selected")
            return {"CANCELLED"}

        prefs = _preferences(context)
        socket_name = prefs.socket_name if prefs is not None else DEFAULT_SOCKET
        connect_timeout = prefs.connect_timeout if prefs is not None else 5.0

        for obj in targets:
            if obj.rotation_mode in {"QUATERNION", "AXIS_ANGLE"}:
                obj.rotation_mode = "XYZ"

        stream = RotationStream(socket_name, connect_timeout=connect_timeout)
        try:
            stream.start()
        except Exception as exc:  # noqa: BLE001 - reported to the user
            message = f"Cannot start the rotation stream: {exc}"
            self.report({"ERROR"}, message)
            _set_status("rotation", message, error=True)
            return {"CANCELLED"}

        self._stream = stream
        self._timer = None
        self._connected_reported = False

        try:
            self._timer = context.window_manager.event_timer_add(
                POLL_INTERVAL, window=context.window
            )
            context.window_manager.modal_handler_add(self)
        except Exception as exc:  # noqa: BLE001 - reported to the user
            stream.stop()
            self._stream = None
            if self._timer is not None:
                context.window_manager.event_timer_remove(self._timer)
                self._timer = None
            message = f"Cannot start the modal rotation: {exc}"
            self.report({"ERROR"}, message)
            _set_status("rotation", message, error=True)
            return {"CANCELLED"}

        _status["rotation"]["running"] = True
        _set_status("rotation", f"Connecting to {socket_name}...")
        self.report({"INFO"}, f"Spatial rotation starting on {socket_name}")
        _tag_view3d_redraw(context)
        return {"RUNNING_MODAL"}

    def modal(self, context, event):
        if event.type == "ESC":
            self._finish(context, "Stopped")
            return {"CANCELLED"}

        if event.type != "TIMER" or self._timer is None:
            return {"PASS_THROUGH"}

        # Blender 5.3's Event RNA has no `timer` property (it was present in
        # older versions). When it exists, use it to ignore foreign timers.
        event_timer = getattr(event, "timer", None)
        if event_timer is not None and event_timer != self._timer:
            return {"PASS_THROUGH"}

        stream = self._stream
        if stream is None:
            return {"PASS_THROUGH"}

        error = stream.error
        if error is not None:
            self.report({"ERROR"}, error)
            self._finish(context, error, error=True)
            return {"CANCELLED"}

        if stream.connected and not self._connected_reported:
            self._connected_reported = True
            _set_status("rotation", "Rotating selected objects (Esc to stop)")
            _tag_view3d_redraw(context)

        dx, dy, dz = stream.accumulator.take()
        if not (dx or dy or dz):
            return {"PASS_THROUGH"}

        targets = context.selected_objects
        if not targets:
            return {"PASS_THROUGH"}

        prefs = _preferences(context)
        sensitivity = prefs.sensitivity if prefs is not None else 1.0
        if apply_rotation(targets, dx, dy, dz, sensitivity) == 0:
            return {"PASS_THROUGH"}

        _tag_view3d_redraw(context)
        context.view_layer.update()
        return {"PASS_THROUGH"}

    def _finish(self, context, detail: str, *, error: bool = False) -> None:
        if self._timer is None and self._stream is None:
            return

        if self._timer is not None:
            try:
                context.window_manager.event_timer_remove(self._timer)
            except Exception:  # noqa: BLE001 - the window may be gone
                pass
            self._timer = None

        if self._stream is not None:
            self._stream.stop()
            self._stream = None

        _status["rotation"]["running"] = False
        _set_status("rotation", detail, error=error)
        _tag_view3d_redraw(context)

    def cancel(self, context):
        self._finish(context, "Stopped")


# ---------------------------------------------------------------------------
# Shift (positioning) operator
# ---------------------------------------------------------------------------


class OBJECT_OT_spatial_shift(bpy.types.Operator):
    """Move selected objects from the Spatial daemon's position stream."""

    bl_idname = "object.spatial_shift"
    bl_label = "Spatial Controller Shift"
    bl_description = (
        "Move the selected objects using the Spatial controller's shift module"
    )
    bl_options = {"REGISTER"}

    _timer = None
    _stream = None
    _targets = None
    _base = None
    _connected_reported = False

    def execute(self, context):
        if _status_for("shift")["running"]:
            self.report({"WARNING"}, "Spatial shift is already running")
            return {"CANCELLED"}

        api, error = _load_position_stream()
        if api is None:
            self.report({"ERROR"}, error)
            _set_status("shift", error, error=True)
            return {"CANCELLED"}
        PositionStream, position_offset = api

        if context.window is None:
            self.report({"ERROR"}, "Spatial shift needs a Blender window")
            return {"CANCELLED"}

        targets = list(context.selected_objects)
        if not targets and context.active_object is not None:
            targets = [context.active_object]
        targets = [obj for obj in targets if hasattr(obj, "location")]
        if not targets:
            self.report({"ERROR"}, "No movable objects selected")
            return {"CANCELLED"}

        # Remember the base locations now. The position stream is absolute, so
        # every update places each object at its initial location plus offset.
        self._base = {obj.name: obj.location.copy() for obj in targets}
        self._targets = targets

        prefs = _preferences(context)
        socket_name = prefs.socket_name if prefs is not None else DEFAULT_SOCKET
        connect_timeout = prefs.connect_timeout if prefs is not None else 5.0

        stream = PositionStream(socket_name, connect_timeout=connect_timeout)
        try:
            stream.start()
        except Exception as exc:  # noqa: BLE001 - reported to the user
            self._base = None
            self._targets = None
            message = f"Cannot start the position stream: {exc}"
            self.report({"ERROR"}, message)
            _set_status("shift", message, error=True)
            return {"CANCELLED"}

        self._stream = stream
        self._timer = None
        self._connected_reported = False

        try:
            self._timer = context.window_manager.event_timer_add(
                POLL_INTERVAL, window=context.window
            )
            context.window_manager.modal_handler_add(self)
        except Exception as exc:  # noqa: BLE001 - reported to the user
            stream.stop()
            self._stream = None
            self._base = None
            self._targets = None
            if self._timer is not None:
                context.window_manager.event_timer_remove(self._timer)
                self._timer = None
            message = f"Cannot start the modal shift: {exc}"
            self.report({"ERROR"}, message)
            _set_status("shift", message, error=True)
            return {"CANCELLED"}

        _status["shift"]["running"] = True
        _set_status("shift", f"Connecting to {socket_name}...")
        self.report({"INFO"}, f"Spatial shift starting on {socket_name}")
        _tag_view3d_redraw(context)
        return {"RUNNING_MODAL"}

    def modal(self, context, event):
        if event.type == "ESC":
            self._finish(context, "Stopped")
            return {"CANCELLED"}

        if event.type != "TIMER" or self._timer is None:
            return {"PASS_THROUGH"}

        event_timer = getattr(event, "timer", None)
        if event_timer is not None and event_timer != self._timer:
            return {"PASS_THROUGH"}

        stream = self._stream
        if stream is None:
            return {"PASS_THROUGH"}

        error = stream.error
        if error is not None:
            self.report({"ERROR"}, error)
            self._finish(context, error, error=True)
            return {"CANCELLED"}

        if stream.connected and not self._connected_reported:
            self._connected_reported = True
            _set_status("shift", "Shifting selected objects (Esc to stop)")
            _tag_view3d_redraw(context)

        position = stream.accumulator.take()
        if position is None:
            return {"PASS_THROUGH"}

        prefs = _preferences(context)
        full_scale = (
            prefs.shift_full_scale if prefs is not None else SHIFT_FULL_SCALE
        )
        sensitivity = (
            prefs.shift_sensitivity if prefs is not None else SHIFT_SENSITIVITY
        )
        invert_z = prefs.shift_invert_z if prefs is not None else True
        offset = Vector(
            position_offset(
                position,
                full_scale=full_scale,
                sensitivity=sensitivity,
                invert_z=invert_z,
            )
        )

        moved = 0
        for obj in self._targets or ():
            # The object may have been deleted while the operator was running.
            if obj.name not in bpy.data.objects or not hasattr(obj, "location"):
                continue

            base = self._base.get(obj.name)
            if base is None:
                base = self._base[obj.name] = obj.location.copy()

            obj.location = base + offset
            obj.update_tag()
            moved += 1

        if moved == 0:
            return {"PASS_THROUGH"}

        _tag_view3d_redraw(context)
        context.view_layer.update()
        return {"PASS_THROUGH"}

    def _finish(self, context, detail: str, *, error: bool = False) -> None:
        if self._timer is None and self._stream is None:
            return

        if self._timer is not None:
            try:
                context.window_manager.event_timer_remove(self._timer)
            except Exception:  # noqa: BLE001 - the window may be gone
                pass
            self._timer = None

        if self._stream is not None:
            self._stream.stop()
            self._stream = None

        self._base = None
        self._targets = None
        _status["shift"]["running"] = False
        _set_status("shift", detail, error=error)
        _tag_view3d_redraw(context)

    def cancel(self, context):
        self._finish(context, "Stopped")


# ---------------------------------------------------------------------------
# Sidebar panel and Object menu entry
# ---------------------------------------------------------------------------


class VIEW3D_PT_spatial_controller(bpy.types.Panel):
    bl_space_type = "VIEW_3D"
    bl_region_type = "UI"
    bl_category = "Spatial"
    bl_label = "Spatial Controller"

    def draw(self, context):
        layout = self.layout
        prefs = _preferences(context)

        if prefs is not None:
            layout.prop(prefs, "socket_name")
            layout.prop(prefs, "sensitivity")

        rotation = _status_for("rotation")
        row = layout.row()
        row.enabled = not rotation["running"]
        row.operator("object.spatial_rotate", text="Start Rotation", icon="PLAY")
        if rotation["detail"]:
            if rotation["error"]:
                layout.label(
                    text=f"Rotation: {rotation['detail']}", icon="ERROR"
                )
            else:
                layout.label(text=f"Rotation: {rotation['detail']}")

        layout.separator()

        if prefs is not None:
            box = layout.box()
            box.label(text="Shift / position")
            box.prop(prefs, "shift_full_scale")
            box.prop(prefs, "shift_sensitivity")
            box.prop(prefs, "shift_invert_z")

        shift = _status_for("shift")
        row = layout.row()
        row.enabled = not shift["running"]
        row.operator("object.spatial_shift", text="Start Shift", icon="PLAY")
        if shift["detail"]:
            if shift["error"]:
                layout.label(text=f"Shift: {shift['detail']}", icon="ERROR")
            else:
                layout.label(text=f"Shift: {shift['detail']}")

        if rotation["running"] or shift["running"]:
            layout.label(text="Press Esc to stop", icon="INFO")

        _, error = _load_rotation_stream()
        if error is None:
            _, error = _load_position_stream()
        if error is not None:
            box = layout.box()
            box.label(text="Daemon client unavailable", icon="ERROR")
            box.label(text="Run: cd blender && uv sync")


def _menu_draw(self, context):
    self.layout.operator(
        OBJECT_OT_spatial_rotate.bl_idname,
        text="Spatial Controller Rotate",
    )
    self.layout.operator(
        OBJECT_OT_spatial_shift.bl_idname,
        text="Spatial Controller Shift",
    )


# ---------------------------------------------------------------------------
# Registration
# ---------------------------------------------------------------------------

_CLASSES = (
    SpatialAddonPreferences,
    OBJECT_OT_spatial_rotate,
    OBJECT_OT_spatial_shift,
    VIEW3D_PT_spatial_controller,
)


def register():
    for kind in ("rotation", "shift"):
        _status[kind]["running"] = False
        _set_status(kind, "Idle")
    for cls in _CLASSES:
        bpy.utils.register_class(cls)
    bpy.types.VIEW3D_MT_object.append(_menu_draw)


def unregister():
    bpy.types.VIEW3D_MT_object.remove(_menu_draw)
    for cls in reversed(_CLASSES):
        bpy.utils.unregister_class(cls)
