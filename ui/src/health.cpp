#include "health.h"

namespace spatial::health {

QString stateName(PositionHealthState state)
{
    switch (state) {
    case PositionHealthState::Init:
        return QStringLiteral("INIT");
    case PositionHealthState::Running:
        return QStringLiteral("RUNNING");
    case PositionHealthState::Degraded:
        return QStringLiteral("DEGRADED");
    case PositionHealthState::Failed:
        return QStringLiteral("FAILED");
    case PositionHealthState::Unspecified:
        return QStringLiteral("UNKNOWN");
    }
    return QStringLiteral("UNKNOWN");
}

QString stateColor(PositionHealthState state)
{
    switch (state) {
    case PositionHealthState::Running:
        return QStringLiteral("#166534");
    case PositionHealthState::Init:
        return QStringLiteral("#0369a1");
    case PositionHealthState::Degraded:
        return QStringLiteral("#b45309");
    case PositionHealthState::Failed:
        return QStringLiteral("#b91c1c");
    case PositionHealthState::Unspecified:
        return QStringLiteral("#64748b");
    }
    return QStringLiteral("#64748b");
}

QString formatMask(quint32 mask)
{
    return QStringLiteral("0x%1")
        .arg(mask, 2, 16, QLatin1Char('0'))
        .toUpper()
        .replace(QStringLiteral("0X"), QStringLiteral("0x"));
}

} // namespace spatial::health
