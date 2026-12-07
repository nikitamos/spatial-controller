#include <QCommandLineOption>
#include <QCommandLineParser>
#include <QCoreApplication>
#include <QTimer>
#include <QDebug>

#include "spatial_client.h"

using some::spatial::daemon::LogEntry;
using some::spatial::daemon::RawPosition;
using some::spatial::daemon::RawRotation;

namespace {

constexpr int kDefaultMessageCount = 3;
constexpr int kTimeoutMs = 5000;

} // namespace

int main(int argc, char *argv[])
{
    QCoreApplication app(argc, argv);
    QCoreApplication::setApplicationName(QStringLiteral("spatial-ui"));
    QCoreApplication::setApplicationVersion(QStringLiteral("0.1.0"));

    QCommandLineParser parser;
    parser.setApplicationDescription(
        QStringLiteral("Command line client for the Spatial controller gRPC daemon."));
    parser.addHelpOption();
    parser.addVersionOption();

    QCommandLineOption socketOption(
        {QStringLiteral("s"), QStringLiteral("socket")},
        QStringLiteral("Unix domain socket path of the daemon."),
        QStringLiteral("path"),
        qEnvironmentVariable("SPATIAL_DAEMON_SOCKET",
                             QStringLiteral("unix-abstract://spatial-daemon")));
    QCommandLineOption countOption(
        {QStringLiteral("n"), QStringLiteral("count")},
        QStringLiteral("Number of messages to print from each stream."),
        QStringLiteral("count"),
        QString::number(kDefaultMessageCount));

    parser.addOption(socketOption);
    parser.addOption(countOption);
    parser.process(app);

    bool ok = false;
    const int messageCount = parser.value(countOption).toInt(&ok);
    if (!ok || messageCount <= 0) {
        qCritical() << "invalid --count value:" << parser.value(countOption);
        return 2;
    }

    const QUrl socketUrl = SpatialClient::urlForSocket(parser.value(socketOption));
    SpatialClient client(socketUrl);

    qInfo().noquote() << "Connecting to" << socketUrl.toString();

    int streamsRemaining = 3;
    bool lastLogDone = false;
    bool failed = false;

    QTimer timeout;
    timeout.setSingleShot(true);
    QObject::connect(&timeout, &QTimer::timeout, &app, [&] {
        qCritical() << "timed out waiting for the daemon";
        failed = true;
        QCoreApplication::exit(1);
    });
    timeout.start(kTimeoutMs);

    const auto finishIfDone = [&] {
        if (!failed && lastLogDone && streamsRemaining == 0) {
            timeout.stop();
            QCoreApplication::quit();
        }
    };

    auto lastLog = client.lastLog();
    QObject::connect(lastLog.get(), &QGrpcOperation::finished, &app,
                     [&](const QGrpcStatus &status) {
                         if (!status.isOk()) {
                             qCritical() << "LastLog failed:" << status.message();
                             failed = true;
                             QCoreApplication::exit(1);
                             return;
                         }

                         const auto entry = lastLog->read<LogEntry>();
                         if (entry)
                             qInfo().noquote() << "[last]" << entry->content();

                         lastLogDone = true;
                         finishIfDone();
                     });

    auto logs = client.watchLogs();
    int logsSeen = 0;
    QObject::connect(logs.get(), &QGrpcServerStream::messageReceived, &app, [&] {
        const auto entry = logs->read<LogEntry>();
        if (!entry || logsSeen >= messageCount)
            return;

        qInfo().noquote() << "[log]" << entry->content();
        if (++logsSeen == messageCount) {
            logs->cancel();
            --streamsRemaining;
            finishIfDone();
        }
    });

    auto rotations = client.rawRotations();
    int rotationsSeen = 0;
    QObject::connect(rotations.get(), &QGrpcServerStream::messageReceived, &app, [&] {
        const auto rotation = rotations->read<RawRotation>();
        if (!rotation || rotationsSeen >= messageCount)
            return;

        qInfo() << "[rotation]" << rotation->rawX() << rotation->rawY() << rotation->rawZ();
        if (++rotationsSeen == messageCount) {
            rotations->cancel();
            --streamsRemaining;
            finishIfDone();
        }
    });

    auto positions = client.rawPositions();
    int positionsSeen = 0;
    QObject::connect(positions.get(), &QGrpcServerStream::messageReceived, &app, [&] {
        const auto position = positions->read<RawPosition>();
        if (!position || positionsSeen >= messageCount)
            return;

        qInfo() << "[position]" << position->rawX() << position->rawY() << position->rawZ();
        if (++positionsSeen == messageCount) {
            positions->cancel();
            --streamsRemaining;
            finishIfDone();
        }
    });

    return QCoreApplication::exec();
}
