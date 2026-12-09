#pragma once

#include <QElapsedTimer>
#include <QMainWindow>
#include <QString>

#include "telemetry.h"

class QComboBox;
class QDockWidget;
class QFrame;
class QLabel;
class QLineEdit;
class QPushButton;
class QTextEdit;
class QTimer;

class DeviceView;
class Sparkline;
class TelemetrySource;
class ValueBar;

/// Prototype control panel for the Spatial controller.
///
/// The window is intentionally built around the live 3D-ish device view:
/// the side column exposes raw normalized values, a trend plot and transport
/// state, while the dock shows the daemon/firmware log stream.
class MainWindow final : public QMainWindow
{
    Q_OBJECT

public:
    explicit MainWindow(QString socketName, bool startInDemo,
                        QWidget *parent = nullptr);
    ~MainWindow() override;

private slots:
    void toggleConnection();
    void onDemoToggled(bool checked);
    void onPositionReceived(const PositionSample &sample);
    void onRotationReceived(const RotationSample &sample);
    void onLogReceived(const LogLine &line);
    void onConnectionChanged(bool connected, const QString &detail);
    void onError(const QString &message);
    void resetTrail();
    void refreshStatistics();

private:
    void buildUi();
    void buildToolbar();
    QWidget *buildSidePanel();
    QFrame *createCard(const QString &title, const QString &hint);
    void startSource();
    void stopSource();
    void setSource(TelemetrySource *source);
    void updatePill(bool connected, const QString &detail);
    void appendLog(const LogLine &line);

    QString m_socketName;

    QLineEdit *m_socketEdit = nullptr;
    QPushButton *m_connectButton = nullptr;
    QPushButton *m_demoButton = nullptr;
    QPushButton *m_logButton = nullptr;
    QDockWidget *m_logDock = nullptr;

    DeviceView *m_view = nullptr;
    Sparkline *m_trend = nullptr;

    QLabel *m_pill = nullptr;
    QLabel *m_sourceLabel = nullptr;
    QLabel *m_socketLabel = nullptr;
    QLabel *m_detailLabel = nullptr;
    QLabel *m_rateLabel = nullptr;
    QLabel *m_samplesLabel = nullptr;
    QLabel *m_ageLabel = nullptr;
    QLabel *m_sessionLabel = nullptr;
    QLabel *m_positionValues[3] = {};
    QLabel *m_rotationValues[3] = {};
    ValueBar *m_positionBars[3] = {};
    ValueBar *m_rotationBars[3] = {};

    QTextEdit *m_log = nullptr;
    QComboBox *m_logFilter = nullptr;

    QTimer *m_statsTimer = nullptr;
    QElapsedTimer m_lastSample;
    QElapsedTimer m_uptime;
    quint64 m_sampleCount = 0;
    quint64 m_rateCount = 0;
    int m_logThreshold = 0;
    bool m_startInDemo = false;

    TelemetrySource *m_source = nullptr;
};
