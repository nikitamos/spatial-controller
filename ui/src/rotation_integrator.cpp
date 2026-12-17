#include "rotation_integrator.h"

#include <cmath>

double wrapDegrees(double degrees)
{
    double wrapped = std::fmod(degrees, 360.0);
    if (wrapped <= -180.0)
        wrapped += 360.0;
    if (wrapped > 180.0)
        wrapped -= 360.0;
    return wrapped == 0.0 ? 0.0 : wrapped;
}

void RotationIntegrator::reset()
{
    m_angles = {};
}

RotationSample RotationIntegrator::integrate(const RotationSample &delta)
{
    m_angles.x = wrapDegrees(m_angles.x + delta.x);
    m_angles.y = wrapDegrees(m_angles.y + delta.y);
    m_angles.z = wrapDegrees(m_angles.z + delta.z);
    return m_angles;
}
