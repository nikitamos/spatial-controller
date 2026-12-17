#pragma once

#include "telemetry.h"

/// Wrap an angle in degrees to `(-180, 180]`.
[[nodiscard]] double wrapDegrees(double degrees);

/// Integrate relative Euler-degree increments from the orientation module.
///
/// The firmware reports the change since the previous valid sample; the UI
/// accumulates those changes. Call `reset()` when the stream or device
/// connection is re-established.
class RotationIntegrator
{
public:
    void reset();

    /// Add one delta and return the resulting absolute Euler angles.
    [[nodiscard]] RotationSample integrate(const RotationSample &delta);
    [[nodiscard]] RotationSample current() const { return m_angles; }

private:
    RotationSample m_angles;
};
