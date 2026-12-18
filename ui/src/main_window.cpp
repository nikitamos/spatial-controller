#include "main_window.h"

#include <QAction>
#include <QApplication>
#include <QComboBox>
#include <QDateTime>
#include <QDockWidget>
#include <QFrame>
#include <QGridLayout>
#include <QHBoxLayout>
#include <QLabel>
#include <QLineEdit>
#include <QLocale>
#include <QMenu>
#include <QMenuBar>
#include <QMessageBox>
#include <QPainter>
#include <QPainterPath>
#include <QPushButton>
#include <QScrollArea>
#include <QScrollBar>
#include <QStatusBar>
#include <QTextDocument>
#include <QTextEdit>
#include <QTimer>
#include <QToolBar>
#include <QVBoxLayout>

#include <algorithm>
#include <cmath>

#include "device_view.h"
#include "health.h"
#include "hid_source.h"
#include "simulated_source.h"
#include "sparkline.h"

#ifndef SPATIAL_HAS_GRPC
#define SPATIAL_HAS_GRPC 0
#endif

#if SPATIAL_HAS_GRPC
#include "grpc_source.h"
#endif

namespace {

const QColor kAxisX(198, 40, 40);   // #c62828
const QColor kAxisY(46, 125, 50);   // #2e7d32
const QColor kAxisZ(21, 101, 192);  // #1565c0

const char *const kStyleSheet = R"(
QMainWindow, QDialog { background: #f4f7fb; }
QWidget#root { background: #f4f7fb; }
QMainWindow::separator { background: #e2e8f0; width: 1px; height: 1px; }

QToolBar {
    background: #ffffff;
    border: 0;
    border-bottom: 1px solid #d6dfea;
    padding: 8px 14px;
    spacing: 8px;
}
QToolBar QLabel { color: #526173; font-size: 12px; }
QLabel#toolbarHint { color: #738296; font-size: 11px; }

QPushButton {
    background: #ffffff;
    border: 1px solid #cbd5e1;
    border-radius: 8px;
    padding: 7px 14px;
    color: #1f2a37;
    font-weight: 600;
}
QPushButton:hover { background: #f1f5f9; border-color: #94a3b8; }
QPushButton:pressed { background: #e2e8f0; }
QPushButton#primary { background: #0e7490; border-color: #0e7490; color: #ffffff; }
QPushButton#primary:hover { background: #155e75; border-color: #155e75; }
QPushButton#ghost { background: transparent; border-color: #cbd5e1; color: #526173; }
QPushButton#ghost:hover { color: #1f2a37; border-color: #94a3b8; background: #f8fafc; }
QPushButton:checked { background: #e0f2fe; border-color: #0284c7; color: #075985; }
QPushButton:disabled { color: #9aa8b8; border-color: #e5ebf2; background: #f8fafc; }

QLineEdit {
    background: #ffffff;
    border: 1px solid #cbd5e1;
    border-radius: 8px;
    padding: 7px 10px;
    color: #1f2a37;
    selection-background-color: #bfdbfe;
    selection-color: #0f172a;
}
QLineEdit:focus { border-color: #0891b2; }

QFrame#card {
    background: #ffffff;
    border: 1px solid #dce4ee;
    border-radius: 14px;
}
QLabel#cardTitle { color: #526173; font-size: 11px; font-weight: 700; }
QLabel#cardHint { color: #64748b; font-size: 11px; }
QLabel#fieldName { color: #64748b; font-size: 11px; }
QLabel#mono {
    font-family: "JetBrains Mono", "Cascadia Mono", "DejaVu Sans Mono", monospace;
    color: #1e293b;
    font-size: 13px;
    font-weight: 600;
}
QLabel#pill { padding: 4px 10px; border-radius: 10px; font-size: 10px; font-weight: 800; }

QTextEdit#log {
    background: #fbfcfe;
    border: 1px solid #dce4ee;
    border-radius: 10px;
    padding: 8px;
    color: #334155;
    font-family: "JetBrains Mono", "Cascadia Mono", "DejaVu Sans Mono", monospace;
    font-size: 11px;
    selection-background-color: #bfdbfe;
    selection-color: #0f172a;
}

QComboBox {
    background: #ffffff;
    border: 1px solid #cbd5e1;
    border-radius: 8px;
    padding: 5px 10px;
    color: #1f2a37;
    min-width: 104px;
}
QComboBox:hover { border-color: #94a3b8; }
QComboBox QAbstractItemView {
    background: #ffffff;
    border: 1px solid #cbd5e1;
    selection-background-color: #dbeafe;
    selection-color: #0f172a;
    color: #1f2a37;
}

QDockWidget { color: #526173; }
QDockWidget::title {
    background: #f8fafc;
    border-top: 1px solid #d6dfea;
    padding: 8px 12px;
    text-align: left;
}
QStatusBar {
    background: #ffffff;
    border-top: 1px solid #d6dfea;
    color: #526173;
}
QStatusBar QLabel { color: #64748b; font-size: 11px; }

QMenuBar { background: #ffffff; color: #334155; }
QMenuBar::item { padding: 5px 10px; background: transparent; }
QMenuBar::item:selected { background: #e2e8f0; border-radius: 6px; }
QMenu { background: #ffffff; border: 1px solid #cbd5e1; color: #1f2a37; padding: 4px; }
QMenu::item { padding: 6px 24px 6px 12px; border-radius: 6px; }
QMenu::item:selected { background: #dbeafe; }

QToolTip {
    background: #ffffff;
    color: #1f2a37;
    border: 1px solid #cbd5e1;
    padding: 4px 8px;
}

QScrollBar:vertical {
    background: transparent;
    width: 10px;
    margin: 2px;
}
QScrollBar::handle:vertical {
    background: #c4d0dd;
    border-radius: 4px;
    min-height: 26px;
}
QScrollBar::handle:vertical:hover { background: #9dadbe; }
QScrollBar::add-line:vertical, QScrollBar::sub-line:vertical { height: 0; }
QScrollBar:horizontal {
    background: transparent;
    height: 10px;
    margin: 2px;
}
QScrollBar::handle:horizontal {
    background: #c4d0dd;
    border-radius: 4px;
    min-width: 26px;
}
QScrollBar::add-line:horizontal, QScrollBar::sub-line:horizontal { width: 0; }
)";

QString formatNumber(double value)
{
    return QString::number(value, 'f', 2);
}

QString severityTag(int severity)
{
    switch (severity) {
    case 0:
        return QStringLiteral("TRACE");
    case 1:
        return QStringLiteral("DEBUG");
    case 2:
        return QStringLiteral("INFO");
    case 3:
        return QStringLiteral("WARN");
    default:
        return QStringLiteral("ERROR");
    }
}

QString severityColor(int severity)
{
    switch (severity) {
    case 0:
    case 1:
        return QStringLiteral("#64748b");
    case 2:
        return QStringLiteral("#0369a1");
    case 3:
        return QStringLiteral("#b45309");
    default:
        return QStringLiteral("#b91c1c");
    }
}

QLabel *fieldLabel(const QString &text, QWidget *parent)
{
    auto *label = new QLabel(text, parent);
    label->setObjectName(QStringLiteral("fieldName"));
    return label;
}

QVBoxLayout *cardLayout(QWidget *card)
{
    return static_cast<QVBoxLayout *>(card->layout());
}

} // namespace

/// Center-origin bar used for normalized values.
class ValueBar final : public QWidget
{
public:
    explicit ValueBar(QColor color, QWidget *parent = nullptr)
        : QWidget(parent), m_color(color)
    {
        setFixedHeight(8);
        setSizePolicy(QSizePolicy::Expanding, QSizePolicy::Fixed);
    }

    void setValue(double value)
    {
        m_value = std::clamp(value, -1.0, 1.0);
        update();
    }

protected:
    void paintEvent(QPaintEvent *) override
    {
        QPainter painter(this);
        painter.setRenderHint(QPainter::Antialiasing, true);

        const QRectF track = QRectF(rect()).adjusted(0, 0.5, 0, -0.5);
        QPainterPath trackPath;
        trackPath.addRoundedRect(track, track.height() / 2.0, track.height() / 2.0);
        painter.fillPath(trackPath, QColor(15, 23, 42, 18));

        painter.save();
        painter.setClipPath(trackPath);

        const double center = track.center().x();
        const double half = track.width() / 2.0;
        const QRectF fill = m_value >= 0.0
            ? QRectF(center, track.top(), half * m_value, track.height())
            : QRectF(center + half * m_value, track.top(),
                     -half * m_value, track.height());

        painter.fillRect(fill, m_color);
        painter.restore();

        painter.setPen(QPen(QColor(15, 23, 42, 65), 1.0));
        painter.drawLine(QPointF(center, track.top()), QPointF(center, track.bottom()));
    }

private:
    QColor m_color;
    double m_value = 0.0;
};

MainWindow::MainWindow(QString socketName,
                       std::optional<SourceMode> initialSource, QWidget *parent)
    : QMainWindow(parent), m_socketName(std::move(socketName))
{
    qApp->setStyleSheet(QString::fromLatin1(kStyleSheet));

    setWindowTitle(QStringLiteral("Spatial Controller — Visualizer"));
    setMinimumSize(1024, 700);
    resize(1360, 900);

    buildUi();

    auto *viewMenu = menuBar()->addMenu(QStringLiteral("&View"));
    auto *resetAction = viewMenu->addAction(QStringLiteral("Reset trail"));
    resetAction->setShortcut(QKeySequence(QStringLiteral("Ctrl+R")));
    connect(resetAction, &QAction::triggered, this, &MainWindow::resetTrail);

    auto *clearAction = viewMenu->addAction(QStringLiteral("Clear log"));
    connect(clearAction, &QAction::triggered, this, [this] {
        if (m_log)
            m_log->clear();
    });

    viewMenu->addSeparator();
    viewMenu->addAction(m_logDock->toggleViewAction());

    auto *connectionMenu = menuBar()->addMenu(QStringLiteral("&Connection"));
    auto *toggleAction = connectionMenu->addAction(
        QStringLiteral("Connect / disconnect"));
    toggleAction->setShortcut(QKeySequence(Qt::Key_F5));
    connect(toggleAction, &QAction::triggered, this,
            &MainWindow::toggleConnection);

    m_statsTimer = new QTimer(this);
    m_statsTimer->setInterval(1000);
    connect(m_statsTimer, &QTimer::timeout, this,
            &MainWindow::refreshStatistics);
    m_statsTimer->start();

    m_watchdogTimer = new QTimer(this);
    m_watchdogTimer->setInterval(100);
    connect(m_watchdogTimer, &QTimer::timeout, this,
            &MainWindow::checkWatchdog);
    m_watchdogTimer->start();

    statusBar()->showMessage(
        QStringLiteral("Ready · choose a source and press Connect"));
    auto *version = new QLabel(QStringLiteral("spatial-ui · prototype"));
    statusBar()->addPermanentWidget(version);

    if (initialSource) {
        const int index =
            m_sourceCombo->findData(static_cast<int>(*initialSource));
        if (index >= 0)
            m_sourceCombo->setCurrentIndex(index);
        startSource();
    } else {
#if !SPATIAL_HAS_GRPC && defined(Q_OS_LINUX)
        // Without the daemon transport, direct USB HID is the only way to get
        // real data, so make it the default selection.
        const int index =
            m_sourceCombo->findData(static_cast<int>(SourceMode::UsbHid));
        if (index >= 0)
            m_sourceCombo->setCurrentIndex(index);
#endif
    }
}

MainWindow::~MainWindow()
{
    if (m_source) {
        disconnect(m_source, nullptr, this, nullptr);
        m_source->stop();
        m_source->deleteLater();
        m_source = nullptr;
    }
}

void MainWindow::buildUi()
{
    buildToolbar();

    auto *root = new QWidget(this);
    root->setObjectName(QStringLiteral("root"));

    auto *layout = new QHBoxLayout(root);
    layout->setContentsMargins(16, 16, 16, 16);
    layout->setSpacing(16);

    auto *left = new QVBoxLayout;
    left->setSpacing(14);

    m_view = new DeviceView(root);
    left->addWidget(m_view, 1);

    QFrame *trendCard = createCard(
        QStringLiteral("POSITION TREND"),
        QStringLiteral("Normalized X / Y / Z · one point per report"));
    m_trend = new Sparkline(trendCard);
    trendCard->layout()->addWidget(m_trend);
    left->addWidget(trendCard, 0);

    layout->addLayout(left, 1);
    layout->addWidget(buildSidePanel(), 0);

    setCentralWidget(root);

    // Log dock.
    m_logDock = new QDockWidget(QStringLiteral("Daemon log"), this);
    m_logDock->setObjectName(QStringLiteral("logDock"));
    m_logDock->setAllowedAreas(Qt::BottomDockWidgetArea);
    m_logDock->setFeatures(QDockWidget::DockWidgetMovable
                           | QDockWidget::DockWidgetFloatable);

    auto *logPanel = new QWidget(m_logDock);
    auto *logLayout = new QVBoxLayout(logPanel);
    logLayout->setContentsMargins(12, 10, 12, 12);
    logLayout->setSpacing(8);

    auto *logHeader = new QHBoxLayout;
    logHeader->setSpacing(8);
    logHeader->addWidget(fieldLabel(QStringLiteral("LEVEL"), logPanel));

    m_logFilter = new QComboBox(logPanel);
    m_logFilter->addItems({QStringLiteral("All levels"),
                           QStringLiteral("Info +"),
                           QStringLiteral("Warning +"),
                           QStringLiteral("Errors")});
    logHeader->addWidget(m_logFilter);

    auto *clearLog = new QPushButton(QStringLiteral("Clear"), logPanel);
    clearLog->setObjectName(QStringLiteral("ghost"));
    logHeader->addWidget(clearLog);
    logHeader->addStretch();
    logHeader->addWidget(new QLabel(
        QStringLiteral("WatchLogs stream · origin + severity"), logPanel));

    m_log = new QTextEdit(logPanel);
    m_log->setObjectName(QStringLiteral("log"));
    m_log->setReadOnly(true);
    m_log->setAcceptRichText(true);
    m_log->document()->setMaximumBlockCount(500);
    m_log->setPlaceholderText(QStringLiteral("No log messages yet."));

    logLayout->addLayout(logHeader);
    logLayout->addWidget(m_log, 1);
    m_logDock->setWidget(logPanel);

    addDockWidget(Qt::BottomDockWidgetArea, m_logDock);
    resizeDocks({m_logDock}, {150}, Qt::Vertical);
    m_logDock->hide();

    connect(m_logButton, &QPushButton::toggled, m_logDock,
            &QDockWidget::setVisible);
    connect(m_logDock, &QDockWidget::visibilityChanged, m_logButton,
            &QPushButton::setChecked);

    connect(m_logFilter, &QComboBox::currentIndexChanged, this,
            [this](int index) {
                const int thresholds[] = {0, 2, 3, 4};
                m_logThreshold = thresholds[std::clamp(index, 0, 3)];
                if (m_log) {
                    m_log->clear();
                    m_log->setPlaceholderText(
                        QStringLiteral("Filter changed — new messages only."));
                }
            });

    connect(clearLog, &QPushButton::clicked, this, [this] {
        if (m_log)
            m_log->clear();
    });
}

void MainWindow::buildToolbar()
{
    auto *toolbar = addToolBar(QStringLiteral("Controls"));
    toolbar->setObjectName(QStringLiteral("mainToolbar"));
    toolbar->setMovable(false);
    toolbar->setFloatable(false);

    m_connectButton = new QPushButton(QStringLiteral("Connect"), this);
    m_connectButton->setObjectName(QStringLiteral("primary"));
    m_connectButton->setMinimumWidth(110);
    m_connectButton->setCursor(Qt::PointingHandCursor);
    m_connectButton->setToolTip(
        QStringLiteral("Open the position, rotation and log streams (F5)"));
    connect(m_connectButton, &QPushButton::clicked, this,
            &MainWindow::toggleConnection);
    toolbar->addWidget(m_connectButton);

    toolbar->addWidget(new QLabel(QStringLiteral("Source"), this));

    m_sourceCombo = new QComboBox(this);
    m_sourceCombo->addItem(QStringLiteral("Daemon (gRPC)"),
                           static_cast<int>(SourceMode::Daemon));
    m_sourceCombo->addItem(QStringLiteral("USB HID (direct)"),
                           static_cast<int>(SourceMode::UsbHid));
    m_sourceCombo->addItem(QStringLiteral("Demo (simulator)"),
                           static_cast<int>(SourceMode::Demo));
    m_sourceCombo->setToolTip(
        QStringLiteral("gRPC daemon, direct /dev/hidraw access, or the "
                       "built-in simulator"));
    connect(m_sourceCombo, &QComboBox::currentIndexChanged, this,
            &MainWindow::onSourceChanged);
    toolbar->addWidget(m_sourceCombo);

    m_logButton = new QPushButton(QStringLiteral("Logs"), this);
    m_logButton->setCheckable(true);
    m_logButton->setCursor(Qt::PointingHandCursor);
    m_logButton->setToolTip(QStringLiteral("Show the daemon log panel"));
    toolbar->addWidget(m_logButton);

    toolbar->addSeparator();
    toolbar->addWidget(new QLabel(QStringLiteral("Daemon socket"), this));

    m_socketEdit = new QLineEdit(m_socketName, this);
    m_socketEdit->setFixedWidth(190);
    m_socketEdit->setPlaceholderText(QStringLiteral("spatial-daemon"));
    m_socketEdit->setToolTip(
        QStringLiteral("Abstract Unix socket name (no leading NUL, no path)"));
    toolbar->addWidget(m_socketEdit);

    auto *spacer = new QWidget(this);
    spacer->setSizePolicy(QSizePolicy::Expanding, QSizePolicy::Preferred);
    toolbar->addWidget(spacer);

    auto *hint = new QLabel(
        QStringLiteral("gRPC daemon · direct HID · simulator"), this);
    hint->setObjectName(QStringLiteral("toolbarHint"));
    toolbar->addWidget(hint);
}

QFrame *MainWindow::createCard(const QString &title, const QString &hint)
{
    auto *card = new QFrame(this);
    card->setObjectName(QStringLiteral("card"));
    card->setFrameShape(QFrame::NoFrame);

    auto *layout = new QVBoxLayout(card);
    layout->setContentsMargins(16, 14, 16, 14);
    layout->setSpacing(8);

    auto *titleLabel = new QLabel(title, card);
    titleLabel->setObjectName(QStringLiteral("cardTitle"));
    layout->addWidget(titleLabel);

    if (!hint.isEmpty()) {
        auto *hintLabel = new QLabel(hint, card);
        hintLabel->setObjectName(QStringLiteral("cardHint"));
        hintLabel->setWordWrap(true);
        layout->addWidget(hintLabel);
    }

    return card;
}

QWidget *MainWindow::buildSidePanel()
{
    auto *panel = new QWidget(this);
    panel->setObjectName(QStringLiteral("sidePanel"));
    panel->setMinimumWidth(318);

    auto *layout = new QVBoxLayout(panel);
    layout->setContentsMargins(0, 0, 12, 0);
    layout->setSpacing(14);

    // ----- Connection -----
    QFrame *connection = createCard(QStringLiteral("CONNECTION"), QString());
    auto *connectionLayout = cardLayout(connection);

    auto *pillRow = new QHBoxLayout;
    m_pill = new QLabel(QStringLiteral("IDLE"), connection);
    m_pill->setObjectName(QStringLiteral("pill"));
    m_pill->setSizePolicy(QSizePolicy::Fixed, QSizePolicy::Fixed);
    pillRow->addWidget(m_pill);
    pillRow->addStretch();
    connectionLayout->addLayout(pillRow);

    auto *connectionGrid = new QGridLayout;
    connectionGrid->setHorizontalSpacing(12);
    connectionGrid->setVerticalSpacing(6);
    connectionGrid->addWidget(fieldLabel(QStringLiteral("Transport"), connection), 0, 0);
    connectionGrid->addWidget(fieldLabel(QStringLiteral("Endpoint"), connection), 1, 0);

    m_sourceLabel = new QLabel(QStringLiteral("—"), connection);
    m_sourceLabel->setObjectName(QStringLiteral("mono"));
    m_sourceLabel->setAlignment(Qt::AlignRight | Qt::AlignVCenter);

    m_socketLabel = new QLabel(m_socketName, connection);
    m_socketLabel->setObjectName(QStringLiteral("mono"));
    m_socketLabel->setAlignment(Qt::AlignRight | Qt::AlignVCenter);
    m_socketLabel->setTextInteractionFlags(Qt::TextSelectableByMouse);
    connectionGrid->addWidget(m_sourceLabel, 0, 1);
    connectionGrid->addWidget(m_socketLabel, 1, 1);
    connectionGrid->setColumnStretch(1, 1);
    connectionLayout->addLayout(connectionGrid);

    m_detailLabel = new QLabel(QStringLiteral("Not connected"), connection);
    m_detailLabel->setObjectName(QStringLiteral("cardHint"));
    m_detailLabel->setWordWrap(true);
    connectionLayout->addWidget(m_detailLabel);

    layout->addWidget(connection);

    // ----- Position -----
    QFrame *position = createCard(
        QStringLiteral("POSITION"),
        QStringLiteral("Normalized: full scale = 32767 counts"));
    auto *positionGrid = new QGridLayout;
    positionGrid->setHorizontalSpacing(10);
    positionGrid->setVerticalSpacing(9);

    const char *positionNames[] = {"X", "Y", "Z"};
    const QColor positionColors[] = {kAxisX, kAxisY, kAxisZ};
    for (int i = 0; i < 3; ++i) {
        auto *axis = new QLabel(QString::fromLatin1(positionNames[i]), position);
        axis->setFixedWidth(14);
        axis->setStyleSheet(
            QStringLiteral("color: %1; font-weight: 800;")
                .arg(positionColors[i].name()));

        auto *bar = new ValueBar(positionColors[i], position);
        m_positionBars[i] = bar;

        auto *value = new QLabel(QStringLiteral("0.00"), position);
        value->setObjectName(QStringLiteral("mono"));
        value->setAlignment(Qt::AlignRight | Qt::AlignVCenter);
        value->setFixedWidth(52);
        value->setStyleSheet(
            QStringLiteral("color: %1;").arg(positionColors[i].name()));
        m_positionValues[i] = value;

        positionGrid->addWidget(axis, i, 0);
        positionGrid->addWidget(bar, i, 1);
        positionGrid->addWidget(value, i, 2);
    }
    positionGrid->setColumnStretch(1, 1);
    cardLayout(position)->addLayout(positionGrid);
    layout->addWidget(position);

    // ----- Orientation -----
    QFrame *orientation = createCard(
        QStringLiteral("ORIENTATION"),
        QStringLiteral("Integrated deltas · absolute Euler angles wrapped ±180°"));
    auto *rotationGrid = new QGridLayout;
    rotationGrid->setHorizontalSpacing(10);
    rotationGrid->setVerticalSpacing(9);

    const char *rotationNames[] = {"RX", "RY", "RZ"};
    for (int i = 0; i < 3; ++i) {
        auto *axis = new QLabel(QString::fromLatin1(rotationNames[i]),
                               orientation);
        axis->setFixedWidth(22);
        axis->setStyleSheet(
            QStringLiteral("color: %1; font-weight: 800;")
                .arg(positionColors[i].name()));

        auto *bar = new ValueBar(positionColors[i], orientation);
        m_rotationBars[i] = bar;

        auto *value = new QLabel(QStringLiteral("0°"), orientation);
        value->setObjectName(QStringLiteral("mono"));
        value->setAlignment(Qt::AlignRight | Qt::AlignVCenter);
        value->setFixedWidth(52);
        m_rotationValues[i] = value;

        rotationGrid->addWidget(axis, i, 0);
        rotationGrid->addWidget(bar, i, 1);
        rotationGrid->addWidget(value, i, 2);
    }
    rotationGrid->setColumnStretch(1, 1);
    cardLayout(orientation)->addLayout(rotationGrid);
    layout->addWidget(orientation);

    // ----- Calibration -----
    QFrame *calibration = createCard(
        QStringLiteral("CALIBRATION"),
        QStringLiteral("Orientation hard-iron calibration · remove the ball "
                       "and hold the controller still (~2 s)"));
    m_calibrationStatusLabel =
        new QLabel(QStringLiteral("Not connected"), calibration);
    m_calibrationStatusLabel->setObjectName(QStringLiteral("cardHint"));
    m_calibrationStatusLabel->setWordWrap(true);
    m_calibrationStatusLabel->setStyleSheet(QStringLiteral("color: #64748b;"));
    cardLayout(calibration)->addWidget(m_calibrationStatusLabel);

    m_calibrateButton = new QPushButton(
        QStringLiteral("Calibrate orientation"), calibration);
    m_calibrateButton->setCursor(Qt::PointingHandCursor);
    m_calibrateButton->setToolTip(
        QStringLiteral("Run orientation-module calibration through the daemon. "
                       "Remove the ball and keep the device still."));
    connect(m_calibrateButton, &QPushButton::clicked, this,
            &MainWindow::calibrateOrientation);
    cardLayout(calibration)->addWidget(m_calibrateButton);
    layout->addWidget(calibration);

    // ----- Position health -----
    QFrame *health = createCard(
        QStringLiteral("POSITION HEALTH"),
        QStringLiteral("D1 = bit 0 .. D5 = bit 4 · masks 0x00 = healthy"));
    auto *healthGrid = new QGridLayout;
    healthGrid->setHorizontalSpacing(12);
    healthGrid->setVerticalSpacing(6);

    const auto addHealthStat = [&](int row, const QString &name,
                                   QLabel *&target) {
        healthGrid->addWidget(fieldLabel(name, health), row, 0);
        target = new QLabel(QStringLiteral("—"), health);
        target->setObjectName(QStringLiteral("mono"));
        target->setAlignment(Qt::AlignRight | Qt::AlignVCenter);
        healthGrid->addWidget(target, row, 1);
    };
    addHealthStat(0, QStringLiteral("State"), m_healthStateLabel);
    addHealthStat(1, QStringLiteral("Faults"), m_healthFaultLabel);
    addHealthStat(2, QStringLiteral("Suspect"), m_healthSuspectLabel);
    addHealthStat(3, QStringLiteral("Saturated"), m_healthSaturatedLabel);
    addHealthStat(4, QStringLiteral("Sustained"), m_healthSustainedLabel);
    addHealthStat(5, QStringLiteral("Verified"), m_healthVerifiedLabel);
    healthGrid->setColumnStretch(1, 1);
    cardLayout(health)->addLayout(healthGrid);
    layout->addWidget(health);

    // ----- Telemetry -----
    QFrame *telemetry = createCard(QStringLiteral("TELEMETRY"), QString());
    auto *telemetryGrid = new QGridLayout;
    telemetryGrid->setHorizontalSpacing(12);
    telemetryGrid->setVerticalSpacing(6);

    const auto addStat = [&](int row, const QString &name, QLabel *&target) {
        telemetryGrid->addWidget(fieldLabel(name, telemetry), row, 0);
        target = new QLabel(QStringLiteral("—"), telemetry);
        target->setObjectName(QStringLiteral("mono"));
        target->setAlignment(Qt::AlignRight | Qt::AlignVCenter);
        telemetryGrid->addWidget(target, row, 1);
    };

    addStat(0, QStringLiteral("Buttons"), m_buttonsLabel);
    addStat(1, QStringLiteral("Report rate"), m_rateLabel);
    addStat(2, QStringLiteral("Samples"), m_samplesLabel);
    addStat(3, QStringLiteral("Last update"), m_ageLabel);
    addStat(4, QStringLiteral("Session"), m_sessionLabel);
    telemetryGrid->setColumnStretch(1, 1);
    cardLayout(telemetry)->addLayout(telemetryGrid);

    auto *note = new QLabel(
        QStringLiteral("Health is streamed independently (HID report 12 or "
                       "WatchPositionHealth). Stale or lost position telemetry "
                       "is flagged automatically and the source reconnects."),
        telemetry);
    note->setObjectName(QStringLiteral("cardHint"));
    note->setWordWrap(true);
    cardLayout(telemetry)->addWidget(note);

    layout->addWidget(telemetry);
    layout->addStretch();

    auto *scroll = new QScrollArea(this);
    scroll->setObjectName(QStringLiteral("sideScroll"));
    scroll->setWidgetResizable(true);
    scroll->setFrameShape(QFrame::NoFrame);
    scroll->setHorizontalScrollBarPolicy(Qt::ScrollBarAlwaysOff);
    scroll->setMinimumWidth(340);
    scroll->setMaximumWidth(390);
    scroll->setWidget(panel);
    scroll->viewport()->setAutoFillBackground(false);
    scroll->setStyleSheet(
        QStringLiteral("QScrollArea { background: transparent; border: none; }"
                       "QScrollArea > QWidget > QWidget { background: transparent; }"));

    return scroll;
}

void MainWindow::toggleConnection()
{
    if (m_source) {
        stopSource();
        return;
    }
    startSource();
}

void MainWindow::onSourceChanged(int index)
{
    Q_UNUSED(index);
    updateControls();
}

SourceMode MainWindow::sourceMode() const
{
    if (!m_sourceCombo)
        return SourceMode::Daemon;
    return static_cast<SourceMode>(m_sourceCombo->currentData().toInt());
}

void MainWindow::updateControls()
{
    const bool daemon = sourceMode() == SourceMode::Daemon;
    if (m_socketEdit)
        m_socketEdit->setEnabled(!m_source && daemon);
    if (m_sourceCombo)
        m_sourceCombo->setEnabled(!m_source);

    if (m_calibrateButton) {
        const bool canCalibrate = m_source && m_connected
            && m_source->supportsCalibration() && !m_calibrating;
        m_calibrateButton->setEnabled(canCalibrate);
        m_calibrateButton->setText(
            m_calibrating ? QStringLiteral("Calibrating…")
                          : QStringLiteral("Calibrate orientation"));
    }
}

void MainWindow::startSource()
{
    stopSource();

    const SourceMode mode = sourceMode();

    if (mode == SourceMode::UsbHid) {
        m_socketLabel->setText(QStringLiteral("USB 0xC0DE:0xCAFE"));
        setSource(new HidTelemetrySource(this));
        return;
    }

    if (mode == SourceMode::Demo) {
        m_socketLabel->setText(QStringLiteral("in-process"));
        setSource(new SimulatedTelemetrySource(this));
        return;
    }

    m_socketName = m_socketEdit->text().trimmed();
    if (m_socketName.isEmpty())
        m_socketName = QStringLiteral("spatial-daemon");
    m_socketLabel->setText(m_socketName);

#if SPATIAL_HAS_GRPC
    setSource(new GrpcTelemetrySource(m_socketName, this));
#else
    QMessageBox::information(
        this, QStringLiteral("Qt Grpc not available"),
        QStringLiteral(
            "This build was configured without the Qt Grpc and Protobuf "
            "modules, so it cannot reach the daemon.\n\nThe visualizer will "
            "use direct USB HID instead when available. You can also select "
            "Demo (simulator) in the Source list."));
#if defined(Q_OS_LINUX)
    const int hidIndex =
        m_sourceCombo->findData(static_cast<int>(SourceMode::UsbHid));
    if (hidIndex >= 0)
        m_sourceCombo->setCurrentIndex(hidIndex);
    m_socketLabel->setText(QStringLiteral("USB 0xC0DE:0xCAFE"));
    setSource(new HidTelemetrySource(this));
#else
    const int demoIndex =
        m_sourceCombo->findData(static_cast<int>(SourceMode::Demo));
    if (demoIndex >= 0)
        m_sourceCombo->setCurrentIndex(demoIndex);
    m_socketLabel->setText(QStringLiteral("in-process"));
    setSource(new SimulatedTelemetrySource(this));
#endif
#endif
}

void MainWindow::stopSource()
{
    if (m_source) {
        disconnect(m_source, nullptr, this, nullptr);
        m_source->stop();
        m_source->deleteLater();
        m_source = nullptr;
    }

    m_connected = false;
    m_hasTelemetry = false;
    m_watchdogArmed = false;
    m_stale = false;
    m_lost = false;
    m_calibrating = false;
    m_connectionDetail.clear();
    m_lastSample.invalidate();
    m_watchdogClock.invalidate();
    m_view->setStale(false);
    resetHealthCard();
    setCalibrationStatus(QStringLiteral("Not connected"),
                         QStringLiteral("#64748b"));

    m_connectButton->setText(QStringLiteral("Connect"));
    m_view->setOnline(false);
    m_sourceLabel->setText(QStringLiteral("—"));
    m_buttonsLabel->setText(QStringLiteral("—"));
    m_rateLabel->setText(QStringLiteral("—"));
    m_ageLabel->setText(QStringLiteral("—"));
    m_sessionLabel->setText(QStringLiteral("—"));
    updatePill(false, QStringLiteral("Not connected"));
    updateControls();
}

void MainWindow::reconnectSource()
{
    if (!m_source)
        return;
    appendLog({QDateTime::currentDateTime().toString(QStringLiteral("HH:mm:ss")),
               QStringLiteral("ui"),
               QStringLiteral("telemetry lost — reconnecting source"), 3});
    startSource();
}

void MainWindow::setSource(TelemetrySource *source)
{
    if (m_source) {
        disconnect(m_source, nullptr, this, nullptr);
        m_source->stop();
        m_source->deleteLater();
        m_source = nullptr;
    }

    m_source = source;
    if (!m_source)
        return;

    connect(m_source, &TelemetrySource::positionReceived, this,
            &MainWindow::onPositionReceived);
    connect(m_source, &TelemetrySource::rotationReceived, this,
            &MainWindow::onRotationReceived);
    connect(m_source, &TelemetrySource::healthReceived, this,
            &MainWindow::onHealthReceived);
    connect(m_source, &TelemetrySource::buttonsReceived, this,
            &MainWindow::onButtonsReceived);
    connect(m_source, &TelemetrySource::logReceived, this,
            &MainWindow::onLogReceived);
    connect(m_source, &TelemetrySource::connectionChanged, this,
            &MainWindow::onConnectionChanged);
    connect(m_source, &TelemetrySource::errorOccurred, this,
            &MainWindow::onError);
    connect(m_source, &TelemetrySource::calibrationFinished, this,
            &MainWindow::onCalibrationFinished);

    m_connected = false;
    m_hasTelemetry = false;
    m_watchdogArmed = false;
    m_stale = false;
    m_lost = false;
    m_calibrating = false;
    m_connectionDetail.clear();
    m_hasHealth = false;
    m_lastHealth = {};

    if (m_source->supportsCalibration())
        setCalibrationStatus(QStringLiteral("Connecting to daemon…"),
                             QStringLiteral("#64748b"));
    else
        setCalibrationStatus(QStringLiteral("Requires Daemon (gRPC) source"),
                             QStringLiteral("#64748b"));

    m_view->clearTrail();
    m_view->setStale(false);
    resetHealthCard();
    m_trend->clear();
    m_sampleCount = 0;
    m_rateCount = 0;
    m_lastSample.invalidate();
    m_watchdogClock.invalidate();
    m_uptime.restart();
    m_sessionLabel->setText(QStringLiteral("00:00"));
    m_buttonsLabel->setText(QStringLiteral("—"));

    m_connectButton->setText(QStringLiteral("Disconnect"));
    m_sourceLabel->setText(m_source->displayName());
    m_view->setOnline(false);
    updatePill(false, QStringLiteral("Starting…"));
    updateControls();

    m_source->start();
}

void MainWindow::noteTelemetry()
{
    const bool recovered = m_stale || m_lost;
    m_lastSample.restart();
    m_watchdogClock.restart();
    m_hasTelemetry = true;
    m_watchdogArmed = true;
    if (!recovered)
        return;

    m_stale = false;
    m_lost = false;
    m_view->setStale(false);
    if (m_connected)
        updatePill(true, m_connectionDetail);
    statusBar()->showMessage(QStringLiteral("Telemetry resumed"), 3000);
}

void MainWindow::onPositionReceived(const PositionSample &sample)
{
    noteTelemetry();
    m_view->setTargetPosition(sample);
    m_trend->addSample(sample);

    const double values[] = {sample.x, sample.y, sample.z};
    for (int i = 0; i < 3; ++i) {
        m_positionValues[i]->setText(formatNumber(values[i]));
        m_positionBars[i]->setValue(values[i]);
    }

    ++m_sampleCount;
    ++m_rateCount;
}

void MainWindow::onRotationReceived(const RotationSample &sample)
{
    noteTelemetry();
    m_view->setTargetRotation(sample);

    const double values[] = {sample.x, sample.y, sample.z};
    for (int i = 0; i < 3; ++i) {
        m_rotationValues[i]->setText(
            QStringLiteral("%1°").arg(std::lround(values[i])));
        m_rotationBars[i]->setValue(std::clamp(values[i] / 180.0, -1.0, 1.0));
    }
}

void MainWindow::onHealthReceived(const PositionHealthSample &health)
{
    if (m_hasHealth && m_lastHealth == health)
        return;

    updateHealthCard(health);

    const int severity = health.state == PositionHealthState::Failed ? 4
        : health.state == PositionHealthState::Degraded ? 3
        : 2;
    const QString summary = QStringLiteral(
        "position health %1 · fault=%2 suspect=%3 saturated=%4 sustained=%5 verified=%6")
        .arg(spatial::health::stateName(health.state),
             spatial::health::formatMask(health.faultMask),
             spatial::health::formatMask(health.suspectMask),
             spatial::health::formatMask(health.saturatedMask),
             spatial::health::formatMask(health.sustainedSaturationMask),
             health.verified ? QStringLiteral("yes") : QStringLiteral("no"));
    appendLog({QDateTime::currentDateTime().toString(QStringLiteral("HH:mm:ss")),
               QStringLiteral("health"), summary, severity});
}

void MainWindow::resetHealthCard()
{
    if (!m_healthStateLabel)
        return;
    QLabel *const labels[] = {
        m_healthStateLabel, m_healthFaultLabel, m_healthSuspectLabel,
        m_healthSaturatedLabel, m_healthSustainedLabel, m_healthVerifiedLabel,
    };
    for (QLabel *label : labels) {
        if (!label)
            continue;
        label->setText(QStringLiteral("—"));
        label->setStyleSheet(QString());
    }
}

void MainWindow::updateHealthCard(const PositionHealthSample &health)
{
    m_hasHealth = true;
    m_lastHealth = health;

    m_healthStateLabel->setText(spatial::health::stateName(health.state));
    m_healthStateLabel->setStyleSheet(
        QStringLiteral("color: %1; font-weight: 800;")
            .arg(spatial::health::stateColor(health.state)));
    m_healthFaultLabel->setText(spatial::health::formatMask(health.faultMask));
    m_healthSuspectLabel->setText(
        spatial::health::formatMask(health.suspectMask));
    m_healthSaturatedLabel->setText(
        spatial::health::formatMask(health.saturatedMask));
    m_healthSustainedLabel->setText(
        spatial::health::formatMask(health.sustainedSaturationMask));
    m_healthVerifiedLabel->setText(
        health.verified ? QStringLiteral("YES") : QStringLiteral("NO"));
    m_healthVerifiedLabel->setStyleSheet(
        health.verified ? QStringLiteral("color: #166534;")
                        : QStringLiteral("color: #b45309;"));
}

void MainWindow::onButtonsReceived(quint32 buttons)
{
    m_buttonsLabel->setText(
        QStringLiteral("0x%1").arg(buttons, 8, 16, QLatin1Char('0')));
}

void MainWindow::onLogReceived(const LogLine &line)
{
    appendLog(line);
}

void MainWindow::onConnectionChanged(bool connected, const QString &detail)
{
    m_connected = connected;
    m_connectionDetail = detail;

    if (connected) {
        m_view->setOnline(true);
        m_watchdogClock.restart();
        m_watchdogArmed = true;
        if (!m_stale)
            updatePill(true, detail);
        if (m_source && m_source->supportsCalibration() && !m_calibrating) {
            setCalibrationStatus(
                QStringLiteral("Ready — remove the ball and hold still (~2 s)"),
                QStringLiteral("#166534"));
        }
        updateControls();
        statusBar()->showMessage(
            QStringLiteral("Connected · %1").arg(detail), 5000);
        return;
    }

    if (m_calibrating) {
        m_calibrating = false;
        setCalibrationStatus(
            QStringLiteral("Calibration interrupted — connection lost"),
            QStringLiteral("#b91c1c"));
    } else if (m_source && m_source->supportsCalibration()) {
        setCalibrationStatus(detail.isEmpty() ? QStringLiteral("Not connected")
                                              : detail,
                             QStringLiteral("#64748b"));
    }

    m_hasTelemetry = false;
    m_watchdogArmed = false;
    m_stale = false;
    m_lost = false;
    m_lastSample.invalidate();
    m_watchdogClock.invalidate();
    m_view->setOnline(false);
    m_view->setStale(false);
    resetHealthCard();
    updatePill(false, detail);

    if (m_buttonsLabel)
        m_buttonsLabel->setText(QStringLiteral("—"));

    updateControls();
    statusBar()->showMessage(detail, 5000);
}

void MainWindow::onError(const QString &message)
{
    appendLog({QDateTime::currentDateTime().toString(QStringLiteral("HH:mm:ss")),
               QStringLiteral("ui"), message, 4});
    statusBar()->showMessage(message, 8000);
}

void MainWindow::updatePill(bool connected, const QString &detail)
{
    QString text;
    QString background;
    QString foreground;

    if (connected) {
        text = QStringLiteral("LIVE");
        background = QStringLiteral("#dcfce7");
        foreground = QStringLiteral("#166534");
    } else if (detail.startsWith(QStringLiteral("telemetry stale"),
                                 Qt::CaseInsensitive)) {
        text = QStringLiteral("STALE");
        background = QStringLiteral("#fef3c7");
        foreground = QStringLiteral("#92400e");
    } else if (detail.startsWith(QStringLiteral("telemetry lost"),
                                 Qt::CaseInsensitive)
               || detail.startsWith(QStringLiteral("telemetry"),
                                    Qt::CaseInsensitive)) {
        text = QStringLiteral("LOST");
        background = QStringLiteral("#fee2e2");
        foreground = QStringLiteral("#991b1b");
    } else if (detail.startsWith(QStringLiteral("connect"), Qt::CaseInsensitive)
               || detail.startsWith(QStringLiteral("starting"),
                                    Qt::CaseInsensitive)) {
        text = QStringLiteral("CONNECTING");
        background = QStringLiteral("#fef3c7");
        foreground = QStringLiteral("#92400e");
    } else if (m_source) {
        text = QStringLiteral("OFFLINE");
        background = QStringLiteral("#fee2e2");
        foreground = QStringLiteral("#991b1b");
    } else {
        text = QStringLiteral("IDLE");
        background = QStringLiteral("#e2e8f0");
        foreground = QStringLiteral("#475569");
    }

    m_pill->setText(text);
    m_pill->setStyleSheet(
        QStringLiteral("background: %1; color: %2; padding: 4px 10px; "
                       "border-radius: 10px; font-size: 10px; "
                       "font-weight: 800;")
            .arg(background, foreground));
    m_detailLabel->setText(detail);
}

void MainWindow::appendLog(const LogLine &line)
{
    if (!m_log || line.severity < m_logThreshold)
        return;

    const QString timestamp = line.timestamp.isEmpty()
        ? QDateTime::currentDateTime().toString(QStringLiteral("HH:mm:ss"))
        : line.timestamp;

    const QString html = QStringLiteral(
        "<span style=\"color:#64748b\">%1</span> "
        "<span style=\"color:%2;font-weight:700\">%3</span> "
        "<span style=\"color:#64748b\">%4</span> "
        "<span style=\"color:#334155\">%5</span>")
        .arg(timestamp.toHtmlEscaped(),
             severityColor(line.severity),
             severityTag(line.severity),
             line.origin.toHtmlEscaped(),
             line.content.toHtmlEscaped());

    m_log->append(html);
    m_log->verticalScrollBar()->setValue(m_log->verticalScrollBar()->maximum());
}

void MainWindow::refreshStatistics()
{
    if (m_rateLabel) {
        const double rate = static_cast<double>(m_rateCount);
        m_rateLabel->setText(rate >= 10.0
            ? QStringLiteral("%1 Hz").arg(rate, 0, 'f', 0)
            : QStringLiteral("%1 Hz").arg(rate, 0, 'f', 1));
    }
    m_rateCount = 0;

    if (m_samplesLabel) {
        m_samplesLabel->setText(
            m_sampleCount == 0 ? QStringLiteral("—")
                               : QLocale().toString(m_sampleCount));
    }

    if (m_ageLabel) {
        if (!m_hasTelemetry || !m_lastSample.isValid()) {
            m_ageLabel->setText(QStringLiteral("—"));
        } else {
            const qint64 milliseconds = m_lastSample.elapsed();
            m_ageLabel->setText(
                milliseconds < 1000
                    ? QStringLiteral("%1 ms").arg(milliseconds)
                    : QStringLiteral("%1 s").arg(milliseconds / 1000.0, 0, 'f', 1));
        }
    }

    if (m_sessionLabel) {
        if (!m_source) {
            m_sessionLabel->setText(QStringLiteral("—"));
        } else {
            const qint64 seconds = m_uptime.elapsed() / 1000;
            m_sessionLabel->setText(
                QStringLiteral("%1:%2").arg(seconds / 60, 2, 10, QLatin1Char('0'))
                    .arg(seconds % 60, 2, 10, QLatin1Char('0')));
        }
    }
}

void MainWindow::checkWatchdog()
{
    if (!m_source || !m_connected || !m_watchdogArmed
        || !m_watchdogClock.isValid()) {
        return;
    }

    const qint64 period = std::max(1, m_source->expectedPeriodMs());
    const qint64 staleAfter = std::max<qint64>(period * 3, 300);
    const qint64 lostAfter = std::max<qint64>(period * 10, 1500);
    const qint64 elapsed = m_watchdogClock.elapsed();

    if (elapsed >= lostAfter) {
        if (m_lost)
            return;
        m_stale = true;
        m_lost = true;
        m_view->setStale(true);
        updatePill(false,
                   QStringLiteral("telemetry lost — reconnecting (%1 ms)")
                       .arg(elapsed));
        statusBar()->showMessage(
            QStringLiteral("Telemetry lost — reconnecting source"), 5000);
        QTimer::singleShot(0, this, [this] { reconnectSource(); });
        return;
    }

    if (elapsed >= staleAfter && !m_stale) {
        m_stale = true;
        m_view->setStale(true);
        updatePill(false,
                   QStringLiteral("telemetry stale · no data for %1 ms")
                       .arg(elapsed));
        statusBar()->showMessage(
            QStringLiteral("Telemetry stale — waiting for device data"), 5000);
    }
}

void MainWindow::calibrateOrientation()
{
    if (!m_source || !m_connected || !m_source->supportsCalibration()
        || m_calibrating) {
        return;
    }

    if (!m_source->calibrateOrientationModule()) {
        const QString message =
            QStringLiteral("Could not start orientation calibration");
        setCalibrationStatus(message, QStringLiteral("#b91c1c"));
        statusBar()->showMessage(message, 5000);
        return;
    }

    m_calibrating = true;
    setCalibrationStatus(
        QStringLiteral("Calibrating orientation — remove the ball and hold "
                       "still (~2 s)…"),
        QStringLiteral("#b45309"));
    updateControls();
}

void MainWindow::onCalibrationFinished(bool success, const QString &message)
{
    m_calibrating = false;
    updateControls();
    setCalibrationStatus(message,
                         success ? QStringLiteral("#166534")
                                 : QStringLiteral("#b91c1c"));
    appendLog({QDateTime::currentDateTime().toString(
                   QStringLiteral("HH:mm:ss")),
               QStringLiteral("calibration"), message, success ? 2 : 4});
    statusBar()->showMessage(message, 6000);
}

void MainWindow::setCalibrationStatus(const QString &message,
                                      const QString &color)
{
    if (!m_calibrationStatusLabel)
        return;
    m_calibrationStatusLabel->setText(message);
    m_calibrationStatusLabel->setStyleSheet(
        QStringLiteral("color: %1;").arg(color));
}

void MainWindow::resetTrail()
{
    if (!m_view)
        return;
    m_view->clearTrail();
    statusBar()->showMessage(QStringLiteral("Motion trail cleared"), 2000);
}
