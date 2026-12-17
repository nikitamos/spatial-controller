#pragma once

#include <QElapsedTimer>
#include <QTimer>
#include <QVector>
#include <QWidget>

#include "telemetry.h"

/// Isometric scene of the 6-DoF controller.
///
/// The widget draws the 2x2 array of Hall sensors plus the central Z sensor,
/// a magnet puck that moves over them, and the orientation triad reported by
/// the second module. Incoming samples are smoothed in real time with
/// exponential smoothing (tau = 40 ms) so timing jitter does not make the
/// motion jump.
class DeviceView final : public QWidget
{
    Q_OBJECT

public:
    explicit DeviceView(QWidget *parent = nullptr);

    void setTargetPosition(const PositionSample &sample);
    void setTargetRotation(const RotationSample &sample);
    void setOnline(bool online);
    void setStale(bool stale);
    void clearTrail();

    [[nodiscard]] QSize sizeHint() const override { return {760, 560}; }
    [[nodiscard]] QSize minimumSizeHint() const override { return {420, 360}; }

protected:
    void paintEvent(QPaintEvent *event) override;

private slots:
    void animate();

private:
    void drawScene(QPainter &painter, const QRectF &panel);
    void drawSensors(QPainter &painter, const QPointF &origin, double scale);
    void drawMagnet(QPainter &painter, const QPointF &origin, double scale);
    void drawHud(QPainter &painter, const QRectF &panel);

    PositionSample m_targetPosition;
    PositionSample m_currentPosition;
    RotationSample m_targetRotation;
    RotationSample m_currentRotation;

    QVector<QPointF> m_trail;
    QTimer m_animation;
    QElapsedTimer m_animationClock;
    QElapsedTimer m_trailClock;
    bool m_hasData = false;
    bool m_online = false;
    bool m_stale = false;
};
