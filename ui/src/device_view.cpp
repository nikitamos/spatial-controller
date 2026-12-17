#include "device_view.h"

#include <QFontMetrics>
#include <QLinearGradient>
#include <QPainter>
#include <QPainterPath>
#include <QPolygonF>
#include <QRadialGradient>
#include <QVector3D>
#include <QtMath>

#include <algorithm>
#include <cmath>

#include "rotation_integrator.h"

namespace {

constexpr double kIso = 0.8660254037844386; // cos(30 deg)

const QColor kBackgroundTop(255, 255, 255);
const QColor kBackgroundBottom(235, 241, 247);
const QColor kPanelBorder(205, 216, 229);
const QColor kPlateTop(230, 237, 245);
const QColor kPlateBottom(203, 213, 225);
const QColor kAccent(14, 116, 144);
const QColor kAxisX(198, 40, 40);
const QColor kAxisY(46, 125, 50);
const QColor kAxisZ(21, 101, 192);
const QColor kSensor(3, 105, 161);
const QColor kMuted(100, 116, 139);

QPointF project(const QPointF &origin, double scale, double x, double y, double z)
{
    return origin
        + QPointF((x - y) * kIso * scale,
                  (x + y) * 0.5 * scale - z * scale);
}

QFont pixelFont(const QFont &base, int pixels, QFont::Weight weight = QFont::Normal)
{
    QFont font = base;
    font.setPixelSize(pixels);
    font.setWeight(weight);
    return font;
}

QVector3D rotatePoint(const QVector3D &v, double ax, double ay, double az)
{
    // Rz * Ry * Rx.
    const double cx = std::cos(ax), sx = std::sin(ax);
    const double cy = std::cos(ay), sy = std::sin(ay);
    const double cz = std::cos(az), sz = std::sin(az);

    QVector3D r = v;
    r = QVector3D(r.x(), cx * r.y() - sx * r.z(), sx * r.y() + cx * r.z());
    r = QVector3D(cy * r.x() + sy * r.z(), r.y(), -sy * r.x() + cy * r.z());
    r = QVector3D(cz * r.x() - sz * r.y(), sz * r.x() + cz * r.y(), r.z());
    return r;
}

QPointF axisScreen(const QVector3D &v, double length)
{
    return QPointF((v.x() - v.y()) * kIso * length,
                   (v.x() + v.y()) * 0.5 * length - v.z() * length);
}

void drawPill(QPainter &painter, const QRectF &rect, const QColor &fill,
              const QColor &textColor, const QString &text, const QFont &font)
{
    painter.setPen(Qt::NoPen);
    painter.setBrush(fill);
    painter.drawRoundedRect(rect, rect.height() / 2.0, rect.height() / 2.0);

    painter.setFont(font);
    painter.setPen(textColor);
    painter.drawText(rect, Qt::AlignCenter, text);
}

} // namespace

DeviceView::DeviceView(QWidget *parent)
    : QWidget(parent)
{
    setAttribute(Qt::WA_OpaquePaintEvent);
    setMinimumSize(minimumSizeHint());

    m_animation.setInterval(16);
    connect(&m_animation, &QTimer::timeout, this, &DeviceView::animate);
    m_animation.start();
    m_animationClock.start();
    m_trailClock.start();
}

void DeviceView::setTargetPosition(const PositionSample &sample)
{
    if (!m_hasData) {
        m_currentPosition = sample;
        m_hasData = true;
    }
    m_targetPosition = sample;
}

void DeviceView::setTargetRotation(const RotationSample &sample)
{
    if (!m_hasData) {
        m_currentRotation = sample;
        m_hasData = true;
    }
    m_targetRotation = sample;
}

void DeviceView::setOnline(bool online)
{
    m_online = online;
    update();
}

void DeviceView::setStale(bool stale)
{
    if (m_stale == stale)
        return;
    m_stale = stale;
    update();
}

void DeviceView::clearTrail()
{
    m_trail.clear();
    m_trailClock.restart();
    update();
}

void DeviceView::animate()
{
    // Elapsed-time based exponential smoothing: alpha = 1 - exp(-dt / tau).
    // This keeps the response consistent if the timer fires late or early.
    const double dt = std::clamp(m_animationClock.restart() / 1000.0, 0.0, 0.1);
    constexpr double kTau = 0.04;
    const double alpha = 1.0 - std::exp(-dt / kTau);
    const auto approach = [alpha](double current, double target) {
        return current + (target - current) * alpha;
    };
    const auto approachAngle = [alpha](double current, double target) {
        const double delta = wrapDegrees(target - current);
        return wrapDegrees(current + delta * alpha);
    };

    m_currentPosition.x = approach(m_currentPosition.x, m_targetPosition.x);
    m_currentPosition.y = approach(m_currentPosition.y, m_targetPosition.y);
    m_currentPosition.z = approach(m_currentPosition.z, m_targetPosition.z);
    m_currentRotation.x = approachAngle(m_currentRotation.x, m_targetRotation.x);
    m_currentRotation.y = approachAngle(m_currentRotation.y, m_targetRotation.y);
    m_currentRotation.z = approachAngle(m_currentRotation.z, m_targetRotation.z);

    if (m_hasData && m_trailClock.elapsed() >= 90) {
        m_trail.append(QPointF(m_currentPosition.x, m_currentPosition.y));
        constexpr int kMaxTrail = 150;
        while (m_trail.size() > kMaxTrail)
            m_trail.removeFirst();
        m_trailClock.restart();
    }

    update();
}

void DeviceView::paintEvent(QPaintEvent *event)
{
    Q_UNUSED(event);

    QPainter painter(this);
    painter.setRenderHint(QPainter::Antialiasing, true);
    painter.setRenderHint(QPainter::TextAntialiasing, true);

    painter.fillRect(rect(), QColor(244, 247, 251));

    const QRectF panel = QRectF(rect()).adjusted(0.5, 0.5, -0.5, -0.5);
    QPainterPath panelPath;
    panelPath.addRoundedRect(panel, 16, 16);

    QLinearGradient background(panel.topLeft(), panel.bottomLeft());
    background.setColorAt(0.0, kBackgroundTop);
    background.setColorAt(1.0, kBackgroundBottom);
    painter.fillPath(panelPath, background);

    painter.save();
    painter.setClipPath(panelPath);
    drawScene(painter, panel);
    if (m_stale && m_hasData) {
        // Dim the last known scene while keeping it visible; the HUD stays
        // crisp and carries the STALE state pill.
        painter.fillRect(panel, QColor(248, 250, 252, 150));
    }
    painter.restore();

    painter.setPen(QPen(kPanelBorder, 1.0));
    painter.setBrush(Qt::NoBrush);
    painter.drawPath(panelPath);

    drawHud(painter, panel);
}

void DeviceView::drawScene(QPainter &painter, const QRectF &panel)
{
    const double scale = std::min(panel.width() / 3.55, panel.height() / 2.95);
    const QPointF origin(panel.center().x(), panel.center().y() + scale * 0.10);

    // Ambient glow behind the device.
    QRadialGradient glow(origin, scale * 2.4);
    glow.setColorAt(0.0, QColor(14, 116, 144, 24));
    glow.setColorAt(1.0, QColor(14, 116, 144, 0));
    painter.setPen(Qt::NoPen);
    painter.setBrush(glow);
    painter.drawEllipse(origin, scale * 2.4, scale * 1.7);

    const QPointF corners[4] = {
        project(origin, scale, -1, -1, 0),
        project(origin, scale, 1, -1, 0),
        project(origin, scale, 1, 1, 0),
        project(origin, scale, -1, 1, 0),
    };

    // Plate shadow.
    QPolygonF shadow;
    for (const auto &corner : corners)
        shadow << corner + QPointF(0, scale * 0.14);
    painter.setBrush(QColor(30, 41, 59, 45));
    painter.setPen(Qt::NoPen);
    painter.drawPolygon(shadow);

    // Plate body.
    QPolygonF plate;
    for (const auto &corner : corners)
        plate << corner;
    QLinearGradient plateGradient(corners[0], corners[2]);
    plateGradient.setColorAt(0.0, kPlateTop);
    plateGradient.setColorAt(1.0, kPlateBottom);
    painter.setBrush(plateGradient);
    painter.setPen(QPen(QColor(100, 116, 139, 150), 1.2));
    painter.drawPolygon(plate);

    // Grid, with major lines at every half unit.
    painter.save();
    QPainterPath platePath;
    platePath.addPolygon(plate);
    platePath.closeSubpath();
    painter.setClipPath(platePath, Qt::IntersectClip);

    for (int i = -4; i <= 4; ++i) {
        const double v = i / 4.0;
        const bool major = i == 0 || i == -4 || i == 4;
        painter.setPen(QPen(QColor(71, 85, 105, major ? 60 : 26), 1.0));
        painter.drawLine(project(origin, scale, v, -1, 0),
                         project(origin, scale, v, 1, 0));
        painter.drawLine(project(origin, scale, -1, v, 0),
                         project(origin, scale, 1, v, 0));
    }
    painter.restore();

    // Zero marker.
    const QPointF zero = project(origin, scale, 0, 0, 0);
    painter.setPen(QPen(QColor(51, 65, 85, 100), 1));
    painter.drawLine(zero + QPointF(-7, 0), zero + QPointF(7, 0));
    painter.drawLine(zero + QPointF(0, -7), zero + QPointF(0, 7));

    // Axis hints on the plate.
    painter.setFont(pixelFont(font(), 10, QFont::DemiBold));
    painter.setPen(kAxisX);
    painter.drawText(project(origin, scale, 1.12, 0, 0) + QPointF(-4, 12), QStringLiteral("X"));
    painter.setPen(kAxisY);
    painter.drawText(project(origin, scale, 0, 1.12, 0) + QPointF(4, 4), QStringLiteral("Y"));

    drawSensors(painter, origin, scale);

    // Motion trail projected onto the plate.
    for (int i = 1; i < m_trail.size(); ++i) {
        const double fade = static_cast<double>(i) / m_trail.size();
        painter.setPen(QPen(QColor(14, 116, 144, static_cast<int>(35 + 145 * fade)),
                            1.8, Qt::SolidLine, Qt::RoundCap));
        painter.drawLine(project(origin, scale, m_trail[i - 1].x(), m_trail[i - 1].y(), 0.012),
                         project(origin, scale, m_trail[i].x(), m_trail[i].y(), 0.012));
    }

    drawMagnet(painter, origin, scale);

    if (!m_hasData) {
        painter.fillRect(panel, QColor(248, 250, 252, 225));

        painter.setFont(pixelFont(font(), 18, QFont::DemiBold));
        painter.setPen(QColor(30, 41, 59));
        painter.drawText(panel.adjusted(0, -14, 0, -14), Qt::AlignCenter,
                         QStringLiteral("Waiting for telemetry"));
        painter.setFont(pixelFont(font(), 12));
        painter.setPen(kMuted);
        painter.drawText(panel.adjusted(0, 24, 0, 24), Qt::AlignCenter,
                         QStringLiteral("Press Connect to start the selected source"));
    }
}

void DeviceView::drawSensors(QPainter &painter, const QPointF &origin, double scale)
{
    struct Sensor {
        double x;
        double y;
        const char *label;
    };

    const Sensor sensors[] = {
        {-0.62, 0.62, "S1"},
        {0.62, 0.62, "S2"},
        {-0.62, -0.62, "S3"},
        {0.62, -0.62, "S4"},
        {0.0, 0.0, "S5"},
    };

    painter.setFont(pixelFont(font(), 9, QFont::DemiBold));

    for (const auto &sensor : sensors) {
        const QPointF center = project(origin, scale, sensor.x, sensor.y, 0.006);
        const double radius = scale * (sensor.label[1] == '5' ? 0.062 : 0.055);

        painter.setPen(Qt::NoPen);
        painter.setBrush(QColor(30, 41, 59, 24));
        painter.drawEllipse(center + QPointF(0, 2), radius * 1.12, radius * 0.62);

        painter.setPen(QPen(sensor.label[1] == '5' ? QColor(109, 40, 217) : kSensor, 1.4));
        painter.setBrush(QColor(248, 250, 252));
        painter.drawEllipse(center, radius, radius * 0.58);

        painter.setBrush(sensor.label[1] == '5' ? QColor(109, 40, 217) : kSensor);
        painter.setPen(Qt::NoPen);
        painter.drawEllipse(center, radius * 0.28, radius * 0.18);

        painter.setPen(QColor(71, 85, 105, 220));
        painter.drawText(QRectF(center.x() - 30, center.y() + radius * 0.75, 60, 14),
                         Qt::AlignHCenter | Qt::AlignTop, QString::fromLatin1(sensor.label));
    }
}

void DeviceView::drawMagnet(QPainter &painter, const QPointF &origin, double scale)
{
    const double x = m_currentPosition.x;
    const double y = m_currentPosition.y;
    const double height = std::clamp(0.38 + 0.46 * m_currentPosition.z, -0.05, 1.05);

    const QPointF base = project(origin, scale, x, y, 0.01);
    const QPointF bottom = project(origin, scale, x, y, height - 0.16);
    const QPointF top = project(origin, scale, x, y, height);
    const double radius = scale * 0.17;

    // Ground shadow: softer and larger when the puck is high.
    const double lift = std::clamp((height - 0.2) / 0.9, 0.0, 1.0);
    painter.setPen(Qt::NoPen);
    painter.setBrush(QColor(30, 41, 59, static_cast<int>(50 - 20 * lift)));
    painter.drawEllipse(base, radius * (1.25 + 0.35 * lift), radius * (0.62 + 0.2 * lift));

    // Height guide.
    painter.setPen(QPen(QColor(21, 101, 192, 150), 1.2, Qt::DashLine));
    painter.drawLine(base, bottom);

    // Glow around the puck.
    QRadialGradient glow(top, radius * 3.2);
    glow.setColorAt(0.0, QColor(14, 116, 144, 55));
    glow.setColorAt(0.55, QColor(14, 116, 144, 15));
    glow.setColorAt(1.0, QColor(14, 116, 144, 0));
    painter.setBrush(glow);
    painter.setPen(Qt::NoPen);
    painter.drawEllipse(top, radius * 3.2, radius * 2.2);

    // Cylinder body.
    const double ellipseRadius = radius * 0.36;
    painter.setBrush(QColor(8, 51, 68));
    painter.setPen(QPen(QColor(14, 116, 144, 180), 1.2));
    painter.drawEllipse(bottom, radius, ellipseRadius);

    QLinearGradient bodyGradient(bottom + QPointF(-radius, 0), bottom + QPointF(radius, 0));
    bodyGradient.setColorAt(0.0, QColor(8, 74, 92));
    bodyGradient.setColorAt(0.45, QColor(14, 116, 144));
    bodyGradient.setColorAt(1.0, QColor(8, 60, 76));
    painter.setBrush(bodyGradient);
    painter.setPen(Qt::NoPen);
    painter.drawRect(QRectF(bottom.x() - radius, top.y(), radius * 2.0,
                            bottom.y() - top.y()));

    QLinearGradient topGradient(top + QPointF(0, -ellipseRadius),
                                top + QPointF(0, ellipseRadius));
    topGradient.setColorAt(0.0, QColor(207, 250, 254));
    topGradient.setColorAt(0.45, QColor(34, 211, 238));
    topGradient.setColorAt(1.0, QColor(14, 116, 144));
    painter.setBrush(topGradient);
    painter.setPen(QPen(QColor(8, 51, 68, 220), 1.2));
    painter.drawEllipse(top, radius, ellipseRadius);

    // Orientation triad. Rotation samples are absolute Euler angles in
    // degrees, integrated by the telemetry source from relative deltas.
    const double ax = qDegreesToRadians(m_currentRotation.x);
    const double ay = qDegreesToRadians(m_currentRotation.y);
    const double az = qDegreesToRadians(m_currentRotation.z);
    const double axisLength = scale * 0.34;

    struct Axis {
        QVector3D vector;
        QColor color;
    };
    const Axis axes[] = {
        {{1, 0, 0}, kAxisX},
        {{0, 1, 0}, kAxisY},
        {{0, 0, 1}, kAxisZ},
    };

    const QPointF pivot = top + QPointF(0, -ellipseRadius * 0.9);
    for (const auto &axis : axes) {
        const QPointF offset = axisScreen(rotatePoint(axis.vector, ax, ay, az), axisLength);
        painter.setPen(QPen(axis.color, 2.2, Qt::SolidLine, Qt::RoundCap));
        painter.drawLine(pivot, pivot + offset);
        painter.setBrush(axis.color);
        painter.setPen(Qt::NoPen);
        painter.drawEllipse(pivot + offset, 2.6, 2.6);
    }

    // Height read-out next to the puck.
    painter.setFont(pixelFont(font(), 10, QFont::DemiBold));
    painter.setPen(QColor(3, 105, 161, 220));
    painter.drawText(top + QPointF(radius * 1.6, -radius * 0.2),
                     QStringLiteral("z %1").arg(m_currentPosition.z, 0, 'f', 2));
}

void DeviceView::drawHud(QPainter &painter, const QRectF &panel)
{
    const QFont titleFont = pixelFont(font(), 11, QFont::Bold);
    QFont spaced = titleFont;
    spaced.setLetterSpacing(QFont::AbsoluteSpacing, 1.6);

    painter.setFont(spaced);
    painter.setPen(QColor(51, 65, 85));
    painter.drawText(panel.adjusted(22, 18, -22, 0), Qt::AlignLeft | Qt::AlignTop,
                     QStringLiteral("DEVICE VIEW"));

    painter.setFont(pixelFont(font(), 10));
    painter.setPen(QColor(100, 116, 139));
    painter.drawText(panel.adjusted(22, 36, -22, 0), Qt::AlignLeft | Qt::AlignTop,
                     QStringLiteral("isometric · X/Y plane · Z = height"));

    // State pill.
    QString text;
    QColor fill;
    QColor textColor;
    if (m_stale) {
        text = QStringLiteral("STALE");
        fill = QColor(254, 243, 199);
        textColor = QColor(146, 64, 14);
    } else if (m_online) {
        text = QStringLiteral("LIVE");
        fill = QColor(220, 252, 231);
        textColor = QColor(22, 101, 52);
    } else if (m_hasData) {
        text = QStringLiteral("STREAM LOST");
        fill = QColor(254, 226, 226);
        textColor = QColor(153, 27, 27);
    } else {
        text = QStringLiteral("IDLE");
        fill = QColor(226, 232, 240);
        textColor = QColor(71, 85, 105);
    }

    const QFont pillFont = pixelFont(font(), 9, QFont::Bold);
    const QFontMetrics metrics(pillFont);
    const double pillWidth = metrics.horizontalAdvance(text) + 22;
    const QRectF pill(panel.right() - pillWidth - 20, panel.top() + 18, pillWidth, 20);
    drawPill(painter, pill, fill, textColor, text, pillFont);

    // Legend.
    const double legendY = panel.bottom() - 20;
    double legendX = panel.left() + 22;
    const QFont legendFont = pixelFont(font(), 10, QFont::DemiBold);
    painter.setFont(legendFont);

    struct Legend {
        QColor color;
        QString text;
    };
    const Legend legends[] = {
        {kAxisX, QStringLiteral("X")},
        {kAxisY, QStringLiteral("Y")},
        {kAxisZ, QStringLiteral("Z")},
        {kAccent, QStringLiteral("trail")},
    };

    for (const auto &item : legends) {
        painter.setPen(QPen(item.color, 2.4, Qt::SolidLine, Qt::RoundCap));
        painter.drawLine(QPointF(legendX, legendY), QPointF(legendX + 14, legendY));
        painter.setPen(QColor(71, 85, 105));
        painter.drawText(QPointF(legendX + 20, legendY + 4), item.text);
        legendX += 30 + QFontMetrics(legendFont).horizontalAdvance(item.text) + 18;
    }
}
