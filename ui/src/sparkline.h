#pragma once

#include <QVector>
#include <QWidget>

#include "telemetry.h"

/// Rolling X/Y/Z trend of the normalized position.
class Sparkline final : public QWidget
{
    Q_OBJECT

public:
    explicit Sparkline(QWidget *parent = nullptr);

    void addSample(const PositionSample &sample);
    void clear();

    [[nodiscard]] QSize sizeHint() const override { return {320, 116}; }
    [[nodiscard]] QSize minimumSizeHint() const override { return {240, 96}; }

    static constexpr int kCapacity = 360;

protected:
    void paintEvent(QPaintEvent *event) override;

private:
    QVector<float> m_x;
    QVector<float> m_y;
    QVector<float> m_z;
};
