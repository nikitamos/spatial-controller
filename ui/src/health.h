#pragma once

#include <QString>

#include "telemetry.h"

namespace spatial::health {

/// Short uppercase label for the health card / status display.
[[nodiscard]] QString stateName(PositionHealthState state);

/// Foreground colour matching `stateName()` on the light theme.
[[nodiscard]] QString stateColor(PositionHealthState state);

/// Format a five-sensor bitmask as uppercase `0xNN`.
[[nodiscard]] QString formatMask(quint32 mask);

} // namespace spatial::health
