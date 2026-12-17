#include "hid_source.h"

#include <QDir>
#include <QFile>
#include <QSocketNotifier>

#include <algorithm>
#include <cerrno>
#include <cstring>

#include "hid_report.h"

#if defined(Q_OS_LINUX)

#include <fcntl.h>
#include <linux/hidraw.h>
#include <sys/ioctl.h>
#include <unistd.h>

namespace {

enum class DescriptorMatch {
    Match,
    Other,
    Unknown,
};

enum class SysfsMatch {
    Match,
    Other,
    Unknown,
};

/// Pre-filter hidraw nodes through sysfs so an unrelated, root-only hidraw
/// node (a laptop keyboard, for example) is not reported as a permission
/// problem for the controller.
SysfsMatch checkSysfs(const QString &name)
{
    QFile uevent(
        QStringLiteral("/sys/class/hidraw/%1/device/uevent").arg(name));
    if (!uevent.open(QIODevice::ReadOnly | QIODevice::Text))
        return SysfsMatch::Unknown;

    const QByteArray contents = uevent.readAll();
    const qsizetype index = contents.indexOf("HID_ID=");
    if (index < 0)
        return SysfsMatch::Unknown;

    qsizetype end = contents.indexOf('\n', index);
    if (end < 0)
        end = contents.size();

    const QList<QByteArray> parts =
        contents.mid(index + 7, end - index - 7).trimmed().split(':');
    if (parts.size() != 3)
        return SysfsMatch::Unknown;

    bool vendorOk = false;
    bool productOk = false;
    const uint vendor = parts[1].toUInt(&vendorOk, 16);
    const uint product = parts[2].toUInt(&productOk, 16);
    if (!vendorOk || !productOk)
        return SysfsMatch::Unknown;

    if (vendor == spatial::hid::kVendorId
        && product == spatial::hid::kProductId) {
        return SysfsMatch::Match;
    }
    return SysfsMatch::Other;
}

/// Check that the interface uses the Generic Desktop / Multi-Axis Controller
/// usage, like the firmware's main HID interface. Composite devices can expose
/// several hidraw nodes with the same VID/PID (for example a mouse interface).
DescriptorMatch checkDescriptor(int fd)
{
    int size = 0;
    if (::ioctl(fd, HIDIOCGRDESCSIZE, &size) < 0 || size <= 0)
        return DescriptorMatch::Unknown;

    hidraw_report_descriptor descriptor{};
    descriptor.size = static_cast<__u32>(size);
    if (::ioctl(fd, HIDIOCGRDESC, &descriptor) < 0)
        return DescriptorMatch::Unknown;

    if (descriptor.size < 4)
        return DescriptorMatch::Unknown;

    if (descriptor.value[0] == 0x05 && descriptor.value[1] == 0x01
        && descriptor.value[2] == 0x09 && descriptor.value[3] == 0x08) {
        return DescriptorMatch::Match;
    }

    return DescriptorMatch::Other;
}

} // namespace

HidTelemetrySource::HidTelemetrySource(QObject *parent)
    : TelemetrySource(parent)
{
    m_retry.setSingleShot(true);
    m_retry.setInterval(1000);
    connect(&m_retry, &QTimer::timeout, this, &HidTelemetrySource::tryOpen);

    // The firmware reports at ~1 kHz; the widgets only need ~60 Hz.
    m_flush.setInterval(16);
    connect(&m_flush, &QTimer::timeout, this, &HidTelemetrySource::flushSamples);
}

HidTelemetrySource::~HidTelemetrySource()
{
    m_retry.stop();
    m_flush.stop();

    if (m_notifier) {
        m_notifier->setEnabled(false);
        m_notifier.reset();
    }
    if (m_fd >= 0)
        ::close(m_fd);
}

QString HidTelemetrySource::displayName() const
{
    return QStringLiteral("USB HID");
}

void HidTelemetrySource::start()
{
    m_running = true;
    m_missingReported = false;
    m_retry.stop();
    tryOpen();
}

void HidTelemetrySource::stop()
{
    m_running = false;
    m_retry.stop();
    m_flush.stop();
    closeDevice();
    emit connectionChanged(false, QStringLiteral("USB HID stopped"));
}

QString HidTelemetrySource::findDevice(bool *permissionDenied) const
{
    *permissionDenied = false;

    const QDir devDir(QStringLiteral("/dev"));
    const QStringList names = devDir.entryList(
        {QStringLiteral("hidraw*")},
        QDir::AllEntries | QDir::System | QDir::NoDotAndDotDot, QDir::Name);

    QString fallback;
    for (const QString &name : names) {
        const SysfsMatch sysfs = checkSysfs(name);
        if (sysfs == SysfsMatch::Other)
            continue;

        const QString path = devDir.filePath(name);
        const QByteArray native = QFile::encodeName(path);
        const int fd = ::open(native.constData(), O_RDONLY | O_NONBLOCK | O_CLOEXEC);
        if (fd < 0) {
            if ((errno == EACCES || errno == EPERM)
                && sysfs == SysfsMatch::Match) {
                *permissionDenied = true;
            }
            continue;
        }

        hidraw_devinfo info{};
        const bool match = ::ioctl(fd, HIDIOCGRAWINFO, &info) == 0
            && static_cast<quint16>(info.vendor) == spatial::hid::kVendorId
            && static_cast<quint16>(info.product) == spatial::hid::kProductId;

        if (!match) {
            ::close(fd);
            continue;
        }

        switch (checkDescriptor(fd)) {
        case DescriptorMatch::Match:
            ::close(fd);
            return path;
        case DescriptorMatch::Unknown:
            if (fallback.isEmpty())
                fallback = path;
            break;
        case DescriptorMatch::Other:
            break;
        }
        ::close(fd);
    }

    return fallback;
}

void HidTelemetrySource::tryOpen()
{
    if (!m_running || m_fd >= 0)
        return;

    bool permissionDenied = false;
    const QString path = findDevice(&permissionDenied);
    if (path.isEmpty()) {
        m_retry.start();
        if (m_missingReported)
            return;

        m_missingReported = true;
        const QString message = permissionDenied
            ? QStringLiteral("No permission for /dev/hidraw* — install "
                             "ui/udev/60-spatial-controller.rules and replug "
                             "the device")
            : QStringLiteral("Spatial controller not found "
                             "(VID 0xC0DE, PID 0xCAFE) — check the USB "
                             "connection");
        emit connectionChanged(false, message);
        emit errorOccurred(message);
        return;
    }

    const QByteArray native = QFile::encodeName(path);
    const int fd = ::open(native.constData(), O_RDONLY | O_NONBLOCK | O_CLOEXEC);
    if (fd < 0) {
        m_retry.start();
        if (m_missingReported)
            return;

        m_missingReported = true;
        const QString message =
            QStringLiteral("Cannot open %1: %2")
                .arg(path, QString::fromLocal8Bit(std::strerror(errno)));
        emit connectionChanged(false, message);
        emit errorOccurred(message);
        return;
    }

    m_fd = fd;
    m_devicePath = path;
    m_missingReported = false;
    m_newPosition = false;
    m_newRotation = false;
    m_rotationIntegrator.reset();
    m_haveButtons = false;
    m_buttons = 0;

    m_notifier = std::make_unique<QSocketNotifier>(m_fd, QSocketNotifier::Read,
                                                   this);
    connect(m_notifier.get(), &QSocketNotifier::activated, this,
            &HidTelemetrySource::onReadyRead);
    m_flush.start();

    emit logReceived({QString(), QStringLiteral("hid"),
                      QStringLiteral("USB HID ready: %1").arg(m_devicePath), 2});
    emit connectionChanged(true,
                           QStringLiteral("USB HID · %1").arg(m_devicePath));
}

void HidTelemetrySource::onReadyRead()
{
    quint8 buffer[64];

    for (;;) {
        const ssize_t count = ::read(m_fd, buffer, sizeof buffer);
        if (count > 0) {
            handleReport(buffer, static_cast<qsizetype>(count));
            continue;
        }
        if (count == 0) {
            deviceLost(QStringLiteral("device closed the stream"));
            return;
        }
        if (errno == EAGAIN || errno == EWOULDBLOCK)
            return;
        if (errno == EINTR)
            continue;
        deviceLost(QString::fromLocal8Bit(std::strerror(errno)));
        return;
    }
}

void HidTelemetrySource::handleReport(const quint8 *data, qsizetype size)
{
    const auto report = spatial::hid::parseSpatialReport(data, size);

    switch (report.kind) {
    case spatial::hid::ParsedReport::Kind::Position:
        m_position = {spatial::hid::normalizeAxis(report.x),
                      spatial::hid::normalizeAxis(report.y),
                      spatial::hid::normalizeAxis(report.z)};
        m_newPosition = true;
        break;

    case spatial::hid::ParsedReport::Kind::Rotation:
        // Firmware reports relative Euler-degree deltas. Integrate them into
        // absolute angles, wrapped to (-180, 180] to avoid discontinuity.
        m_rotation = m_rotationIntegrator.integrate(
            {static_cast<double>(report.x),
             static_cast<double>(report.y),
             static_cast<double>(report.z)});
        m_newRotation = true;
        break;

    case spatial::hid::ParsedReport::Kind::Health: {
        PositionHealthSample health;
        health.state = static_cast<PositionHealthState>(
            std::clamp<int>(report.healthState + 1, 1, 4));
        health.faultMask = report.faultMask;
        health.suspectMask = report.suspectMask;
        health.saturatedMask = report.saturatedMask;
        health.sustainedSaturationMask = report.sustainedSaturationMask;
        health.verified = report.verified;
        emit healthReceived(health);
        break;
    }

    case spatial::hid::ParsedReport::Kind::Buttons:
        if (!m_haveButtons || report.buttons != m_buttons) {
            m_buttons = report.buttons;
            m_haveButtons = true;
            emit buttonsReceived(m_buttons);
            emit logReceived(
                {QString(), QStringLiteral("hid"),
                 QStringLiteral("buttons: 0x%1")
                     .arg(m_buttons, 8, 16, QLatin1Char('0')),
                 2});
        }
        break;

    case spatial::hid::ParsedReport::Kind::Unknown:
        break;
    }
}

void HidTelemetrySource::flushSamples()
{
    if (m_newPosition) {
        m_newPosition = false;
        emit positionReceived(m_position);
    }
    if (m_newRotation) {
        m_newRotation = false;
        emit rotationReceived(m_rotation);
    }
}

void HidTelemetrySource::deviceLost(const QString &reason)
{
    if (!m_running)
        return;

    closeDevice();
    m_flush.stop();
    m_missingReported = false;

    const QString message =
        QStringLiteral("USB HID disconnected: %1").arg(reason);
    emit connectionChanged(false, message);
    emit errorOccurred(message);
    m_retry.start();
}

void HidTelemetrySource::closeDevice()
{
    if (m_notifier) {
        // `deviceLost()` runs inside the notifier's own signal handler, so the
        // notifier must be destroyed from the event loop.
        m_notifier->setEnabled(false);
        m_notifier->deleteLater();
        m_notifier.release();
    }
    if (m_fd >= 0) {
        ::close(m_fd);
        m_fd = -1;
    }
    m_devicePath.clear();
    m_newPosition = false;
    m_newRotation = false;
    m_rotationIntegrator.reset();
}

#else // !Q_OS_LINUX

HidTelemetrySource::HidTelemetrySource(QObject *parent)
    : TelemetrySource(parent)
{
}

HidTelemetrySource::~HidTelemetrySource() = default;

QString HidTelemetrySource::displayName() const
{
    return QStringLiteral("USB HID");
}

void HidTelemetrySource::start()
{
    m_running = true;
    const QString message =
        QStringLiteral("Direct USB HID is only available on Linux");
    emit connectionChanged(false, message);
    emit errorOccurred(message);
}

void HidTelemetrySource::stop()
{
    m_running = false;
    emit connectionChanged(false, QStringLiteral("USB HID stopped"));
}

void HidTelemetrySource::tryOpen()
{
}

void HidTelemetrySource::onReadyRead()
{
}

void HidTelemetrySource::flushSamples()
{
}

#endif // Q_OS_LINUX
