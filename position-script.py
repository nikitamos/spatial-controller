"""
Move selected Blender object(s) using the position report of the USB
multi-axis HID controller.

Report layout (per the supplied report descriptor, Report ID 0x01):
    byte 0     : Report ID (0x01)
    bytes 1-2  : X  (int16, little-endian, absolute, -32768..32767)
    bytes 3-4  : Y  (int16, little-endian, absolute, -32768..32767)
    bytes 5-6  : Z  (int16, little-endian, absolute, -32768..32767)

The values are already zeroed and normalized by the firmware, so the object
is placed at its initial location plus the scaled offset. The report is
absolute, therefore there is no drift over time.

Run from Blender's Text Editor or via `blender --python <this file>`.
Press ESC to stop.
"""

import struct

import bpy
import hid
from mathutils import Vector

# ---------------------------------------------------------------------------
# Configuration
# ---------------------------------------------------------------------------
POLL_INTERVAL   = 0.01    # seconds between HID reads (~100 Hz)
HID_USAGE_PAGE  = 0x01    # Generic Desktop
HID_USAGE       = 0x08    # Multi Axis
REPORT_ID       = 0x01
REPORT_LEN      = 7       # ID + X(2) + Y(2) + Z(2)

# Displacement corresponding to the full i16 scale, in Blender units (m).
# The current firmware calibration maps its working range (~±10 mm) to the
# full scale. Recheck this after calibrating `PositionCalibration::DEFAULT`.
FULL_SCALE      = 0.010
# Extra multiplier to taste.  With FULL_SCALE = 0.010, SENSITIVITY = 30
# maps the full firmware range to about 30 cm in Blender.
SENSITIVITY     = 30.0
# Per-axis direction. The firmware increases Z when the handle is pressed
# down, while Blender's Z axis points up, so Z is inverted here.
SIGN            = Vector((1.0, 1.0, -1.0))

# If you know them, hard-code VID/PID to be safe. Leave as None to auto-detect.
VENDOR_ID       = 0xc0de
PRODUCT_ID      = 0xcafe

# Set True to print every report / refresh the selection each tick.
VERBOSE         = True

# Temporary diagnostic log.  Written from the modal operator so the state can
# be inspected even when Blender was started without a terminal.
DEBUG_LOG       = "/tmp/opencode/blender-hid-debug.log"
SCRIPT_VERSION  = "debug2"

try:
    with open(DEBUG_LOG, "w", encoding="utf-8") as _log_file:
        _log_file.write(f"module loaded {SCRIPT_VERSION}\n")
except Exception:  # noqa: BLE001
    pass


def _find_device_info():
    """Return the hid.enumerate() entry for our controller, or None."""
    fallback = None
    for info in hid.enumerate():
        if VENDOR_ID is not None and info.get("vendor_id") != VENDOR_ID:
            continue
        if PRODUCT_ID is not None and info.get("product_id") != PRODUCT_ID:
            continue

        if (info.get("usage_page") == HID_USAGE_PAGE and
                info.get("usage") == HID_USAGE):
            return info

        if fallback is None:
            fallback = info
    return fallback


def _tag_view3d_redraw(context):
    """Force every 3D View to redraw on the next UI tick."""
    for area in context.screen.areas:
        if area.type == "VIEW_3D":
            area.tag_redraw()


class OBJECT_OT_hid_move(bpy.types.Operator):
    """Modal operator: move selected objects from a HID position report."""
    bl_idname = "object.hid_move"
    bl_label = "HID Move Selected"
    bl_options = {"REGISTER"}

    _timer = None
    _dev   = None
    _base  = None
    _targets = None
    _log = None
    _ticks = 0
    _last_position = None

    def _debug(self, message):
        if self._log is not None:
            try:
                self._log.write(message + "\n")
                self._log.flush()
            except Exception:  # noqa: BLE001
                pass

    # ------------------------------------------------------------------
    def execute(self, context):
        info = _find_device_info()
        if info is None:
            self.report({"ERROR"}, "HID device not found")
            return {"CANCELLED"}

        try:
            dev = hid.device()
            dev.open_path(info["path"])
            dev.set_nonblocking(1)
        except Exception as exc:                       # noqa: BLE001
            self.report({"ERROR"}, f"Cannot open HID device: {exc}")
            return {"CANCELLED"}

        # Remember the targets now.  Re-reading context.selected_objects on
        # every tick would silently stop moving if the selection is cleared
        # while the modal operator is running.
        targets = list(context.selected_objects)
        if not targets and context.active_object is not None:
            targets = [context.active_object]
        if not targets:
            dev.close()
            self.report({"ERROR"}, "No objects selected")
            return {"CANCELLED"}

        self._dev = dev
        self._targets = targets
        self._base = {}
        self._ticks = 0
        self._last_position = None
        try:
            self._log = open(DEBUG_LOG, "a", buffering=1)
        except Exception:  # noqa: BLE001
            self._log = None
        self._debug("execute targets=" + ", ".join(obj.name for obj in targets))
        self._timer = context.window_manager.event_timer_add(
            POLL_INTERVAL, window=context.window
        )
        context.window_manager.modal_handler_add(self)

        self.report({"INFO"}, f"HID move started {SCRIPT_VERSION}: " +
                    ", ".join(obj.name for obj in targets))
        return {"RUNNING_MODAL"}

    # ------------------------------------------------------------------
    def modal(self, context, event):
        if event.type == "ESC":
            self.cancel(context)
            return {"CANCELLED"}

        if event.type != "TIMER":
            return {"PASS_THROUGH"}

        self._ticks += 1
        self._debug(f"tick {self._ticks}")
        if self._ticks % 100 == 0:
            if self._last_position is None:
                self.report({"INFO"}, f"HID: no data (ticks={self._ticks})")
            else:
                p = self._last_position
                self.report({"INFO"}, f"HID: x={p.x:.0f} y={p.y:.0f} z={p.z:.0f}")

        position = None

        # Several report types share the endpoint; drain everything that is
        # available and keep only the position report.
        while True:
            try:
                data = self._dev.read(REPORT_LEN, 0)  # non-blocking
                self._debug(f"read {list(data) if data else None}")
            except Exception as exc:                  # noqa: BLE001
                self.report({"ERROR"}, f"Error reading data: {exc}")
                self._debug(f"read error {exc}")
                self.cancel(context)
                return {"CANCELLED"}

            if not data:
                break
            if len(data) < REPORT_LEN or data[0] != REPORT_ID:
                if VERBOSE:
                    print(f"Ignoring HID report {list(data)}")
                continue

            x, y, z = struct.unpack_from("<hhh", bytes(data), 1)
            position = Vector((x, y, z))
            self._last_position = position
            if VERBOSE:
                print(f"HID position: x={x} y={y} z={z}")

        if position is None:
            return {"PASS_THROUGH"}

        offset = Vector((
            position.x * FULL_SCALE / 32767.0 * SIGN.x * SENSITIVITY,
            position.y * FULL_SCALE / 32767.0 * SIGN.y * SENSITIVITY,
            position.z * FULL_SCALE / 32767.0 * SIGN.z * SENSITIVITY,
        ))
        self._debug(f"offset {tuple(offset)}")

        for obj in self._targets:
            # The object may have been deleted while the operator was running.
            if obj.name not in bpy.data.objects or not hasattr(obj, "location"):
                continue

            base = self._base.get(obj.name)
            if base is None:
                base = self._base[obj.name] = obj.location.copy()

            obj.location = base + offset
            self._debug(f"set {obj.name} loc={tuple(obj.location)}")
            obj.update_tag()

        _tag_view3d_redraw(context)
        context.view_layer.update()

        return {"PASS_THROUGH"}

    # ------------------------------------------------------------------
    def cancel(self, context):
        self._debug("cancel")
        if self._timer is not None:
            context.window_manager.event_timer_remove(self._timer)
            self._timer = None
        if self._dev is not None:
            try:
                self._dev.close()
            except Exception:  # noqa: BLE001
                pass
            self._dev = None
        if self._log is not None:
            try:
                self._log.close()
            except Exception:  # noqa: BLE001
                pass
            self._log = None
        self._base = None
        self._targets = None


# ---------------------------------------------------------------------------
# Registration
# ---------------------------------------------------------------------------
_classes = (OBJECT_OT_hid_move,)


def register():
    for c in _classes:
        bpy.utils.register_class(c)


def unregister():
    for c in reversed(_classes):
        bpy.utils.unregister_class(c)


if __name__ == "__main__":
    try:
        unregister()
    except Exception:  # noqa: BLE001
        pass
    register()
    bpy.ops.object.hid_move()
