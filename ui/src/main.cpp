#include <QApplication>
#include <QCommandLineOption>
#include <QCommandLineParser>
#include <QStyleFactory>
#include <QTimer>

#include <optional>

#include "main_window.h"

int main(int argc, char *argv[])
{
    QApplication app(argc, argv);
    QApplication::setApplicationName(QStringLiteral("spatial-ui"));
    QApplication::setApplicationVersion(QStringLiteral("0.3.0"));
    QApplication::setOrganizationName(QStringLiteral("Spatial"));

    if (auto *fusion = QStyleFactory::create(QStringLiteral("Fusion")))
        QApplication::setStyle(fusion);

    QCommandLineParser parser;
    parser.setApplicationDescription(
        QStringLiteral("Visualizer for the Spatial 6-DoF controller."));
    parser.addHelpOption();
    parser.addVersionOption();

    QCommandLineOption socketOption(
        {QStringLiteral("s"), QStringLiteral("socket")},
        QStringLiteral("Name of the daemon abstract socket to connect to."),
        QStringLiteral("name"),
        qEnvironmentVariable("SPATIAL_DAEMON_SOCKET",
                             QStringLiteral("spatial-daemon")));
    QCommandLineOption demoOption(
        QStringLiteral("demo"),
        QStringLiteral("Start with generated telemetry instead of the daemon."));
    QCommandLineOption hidOption(
        QStringLiteral("hid"),
        QStringLiteral("Read the controller directly from /dev/hidraw*."));
    QCommandLineOption screenshotOption(
        QStringLiteral("screenshot"),
        QStringLiteral("Save a window screenshot to <file> and exit."),
        QStringLiteral("file"));

    parser.addOption(socketOption);
    parser.addOption(demoOption);
    parser.addOption(hidOption);
    parser.addOption(screenshotOption);
    parser.process(app);

    std::optional<SourceMode> initialSource;
    if (parser.isSet(hidOption))
        initialSource = SourceMode::UsbHid;
    else if (parser.isSet(demoOption))
        initialSource = SourceMode::Demo;

    MainWindow window(parser.value(socketOption), initialSource);
    window.show();

    if (parser.isSet(screenshotOption)) {
        const QString path = parser.value(screenshotOption);
        QTimer::singleShot(1600, &window, [&window, &app, path] {
            const bool saved = window.grab().save(path);
            qInfo("screenshot %s: %s", saved ? "saved" : "failed",
                  qPrintable(path));
            app.quit();
        });
    }

    return QApplication::exec();
}
