#pragma once

#include <QElapsedTimer>
#include <QMainWindow>
#include <QString>

#include <optional>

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

/// Transport selected in the toolbar.
enum class SourceMode {
    Daemon = 0,
    UsbHid = 1,
    Demo = 2,
};

/// Prototype control panel for the Spatial controller.
///
/// The window is intentionally built around the live 3D-ish device view:
/// the side column exposes raw normalized values, a trend plot and transport
/// state, while the dock shows the daemon/firmware log stream.
class MainWindow final : public QMainWindow
{
    Q_OBJECT

public:
    explicit MainWindow(QString socketName,
                        std::optional<SourceMode> initialSource = std::nullopt,
                        QWidget *parent = nullptr);
    ~MainWindow() override;

private slots:
    void toggleConnection();
    void onSourceChanged(int index);
    void onPositionReceived(const PositionSample &sample);
    void onRotationReceived(const RotationSample &sample);
    void onHealthReceived(const PositionHealthSample &health);
    void onButtonsReceived(quint32 buttons);
    void onLogReceived(const LogLine &line);
    void onConnectionChanged(bool connected, const QString &detail);
    void onError(const QString &message);
    void calibrateOrientation();
    void onCalibrationFinished(bool success, const QString &message);
    void resetTrail();
    void refreshStatistics();
    void checkWatchdog();

private:
    void buildUi();
    void buildToolbar();
    QWidget *buildSidePanel();
    QFrame *createCard(const QString &title, const QString &hint);
    void startSource();
    void stopSource();
    void reconnectSource();
    void setSource(TelemetrySource *source);
    void updateControls();
    [[nodiscard]] SourceMode sourceMode() const;
    void updatePill(bool connected, const QString &detail);
    void appendLog(const LogLine &line);
    void noteTelemetry();
    void resetHealthCard();
    void updateHealthCard(const PositionHealthSample &health);
    void setCalibrationStatus(const QString &message, const QString &color);

    QString m_socketName;

    QLineEdit *m_socketEdit = nullptr;
    QPushButton *m_connectButton = nullptr;
    QComboBox *m_sourceCombo = nullptr;
    QPushButton *m_logButton = nullptr;
    QPushButton *m_calibrateButton = nullptr;
    QLabel *m_calibrationStatusLabel = nullptr;
    QDockWidget *m_logDock = nullptr;

    DeviceView *m_view = nullptr;
    Sparkline *m_trend = nullptr;

    QLabel *m_pill = nullptr;
    QLabel *m_sourceLabel = nullptr;
    QLabel *m_socketLabel = nullptr;
    QLabel *m_detailLabel = nullptr;
    QLabel *m_buttonsLabel = nullptr;
    QLabel *m_rateLabel = nullptr;
    QLabel *m_samplesLabel = nullptr;
    QLabel *m_ageLabel = nullptr;
    QLabel *m_sessionLabel = nullptr;
    QLabel *m_positionValues[3] = {};
    QLabel *m_rotationValues[3] = {};
    QLabel *m_healthStateLabel = nullptr;
    QLabel *m_healthFaultLabel = nullptr;
    QLabel *m_healthSuspectLabel = nullptr;
    QLabel *m_healthSaturatedLabel = nullptr;
    QLabel *m_healthSustainedLabel = nullptr;
    QLabel *m_healthVerifiedLabel = nullptr;
    ValueBar *m_positionBars[3] = {};
    ValueBar *m_rotationBars[3] = {};

    QTextEdit *m_log = nullptr;
    QComboBox *m_logFilter = nullptr;

    QTimer *m_statsTimer = nullptr;
    QTimer *m_watchdogTimer = nullptr;
    QElapsedTimer m_lastSample;
    QElapsedTimer m_watchdogClock;
    QElapsedTimer m_uptime;
    quint64 m_sampleCount = 0;
    quint64 m_rateCount = 0;
    int m_logThreshold = 0;

    TelemetrySource *m_source = nullptr;
    PositionHealthSample m_lastHealth;
    QString m_connectionDetail;
    bool m_hasHealth = false;
    bool m_connected = false;
    bool m_hasTelemetry = false;
    bool m_watchdogArmed = false;
    bool m_stale = false;
    bool m_lost = false;
    bool m_calibrating = false;
};
