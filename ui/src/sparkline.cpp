#include "sparkline.h"

#include <QFontMetrics>
#include <QPainter>
#include <QPainterPath>

#include <algorithm>

namespace {

const QColor kAxisX(255, 107, 107);
const QColor kAxisY(74, 222, 128);
const QColor kAxisZ(56, 189, 248);
const QColor kMuted(95, 115, 134);

void append(QVector<float> &values, float value)
{
    values.append(value);
    if (values.size() > Sparkline::kCapacity)
        values.remove(0, values.size() - Sparkline::kCapacity);
}

} // namespace

Sparkline::Sparkline(QWidget *parent)
    : QWidget(parent)
{
    setMinimumSize(minimumSizeHint());
}

void Sparkline::addSample(const PositionSample &sample)
{
    append(m_x, static_cast<float>(sample.x));
    append(m_y, static_cast<float>(sample.y));
    append(m_z, static_cast<float>(sample.z));
    update();
}

void Sparkline::clear()
{
    m_x.clear();
    m_y.clear();
    m_z.clear();
    update();
}

void Sparkline::paintEvent(QPaintEvent *event)
{
    Q_UNUSED(event);

    QPainter painter(this);
    painter.setRenderHint(QPainter::Antialiasing, true);

    const QRectF plot = QRectF(rect()).adjusted(34, 8, -8, -20);
    if (plot.width() <= 10 || plot.height() <= 10)
        return;

    QFont valueFont = font();
    valueFont.setPixelSize(9);
    painter.setFont(valueFont);

    // Horizontal grid and value labels.
    for (int i = 0; i <= 4; ++i) {
        const double value = 1.0 - i * 0.5;
        const double y = plot.top() + plot.height() * i / 4.0;
        painter.setPen(QPen(QColor(130, 165, 195, i == 2 ? 52 : 22), 1.0));
        painter.drawLine(QPointF(plot.left(), y), QPointF(plot.right(), y));

        painter.setPen(kMuted);
        painter.drawText(QRectF(0, y - 7, plot.left() - 6, 14),
                         Qt::AlignRight | Qt::AlignVCenter,
                         QString::number(value, 'f', 1));
    }

    painter.setPen(QPen(QColor(130, 165, 195, 22), 1.0));
    for (int i = 0; i <= 4; ++i) {
        const double x = plot.left() + plot.width() * i / 4.0;
        painter.drawLine(QPointF(x, plot.top()), QPointF(x, plot.bottom()));
    }

    painter.setPen(kMuted);
    painter.drawText(QRectF(plot.left(), plot.bottom() + 4, plot.width(), 14),
                     Qt::AlignRight | Qt::AlignTop, QStringLiteral("≈ last 30 s"));

    const int count = m_x.size();
    if (count < 2) {
        painter.setPen(kMuted);
        painter.drawText(plot, Qt::AlignCenter, QStringLiteral("Waiting for samples…"));
        return;
    }

    const auto valueToY = [&](double value) {
        return plot.top() + (1.0 - (std::clamp(value, -1.0, 1.0) + 1.0) / 2.0) * plot.height();
    };
    const auto sampleX = [&](int index) {
        return plot.left() + plot.width() * index / static_cast<double>(kCapacity - 1);
    };

    const auto drawSeries = [&](const QVector<float> &values, const QColor &color) {
        QPainterPath path;
        for (int i = 0; i < values.size(); ++i) {
            const QPointF point(sampleX(i), valueToY(values[i]));
            if (i == 0)
                path.moveTo(point);
            else
                path.lineTo(point);
        }

        painter.setPen(QPen(color, 1.7, Qt::SolidLine, Qt::RoundCap, Qt::RoundJoin));
        painter.setBrush(Qt::NoBrush);
        painter.drawPath(path);

        if (!values.isEmpty()) {
            painter.setBrush(color);
            painter.setPen(Qt::NoPen);
            painter.drawEllipse(QPointF(sampleX(values.size() - 1),
                                        valueToY(values.last())),
                                2.6, 2.6);
        }
    };

    drawSeries(m_x, kAxisX);
    drawSeries(m_y, kAxisY);
    drawSeries(m_z, kAxisZ);
}
