#include "spatial_local_channel.h"

#include <QByteArray>
#include <QByteArrayView>
#include <QList>
#include <QLocalSocket>
#include <QMultiHash>
#include <QPointer>
#include <QTimer>
#include <QtEndian>

#include <optional>
#include <utility>

#include <QtGrpc/qgrpccalloptions.h>
#include <QtGrpc/qgrpcchanneloptions.h>
#include <QtGrpc/qgrpcoperationcontext.h>
#include <QtGrpc/qgrpcstatus.h>
#include <QtNetwork/qhttp2configuration.h>
#include <QtProtobuf/qprotobufserializer.h>

#include <private/hpack_p.h>
#include <private/qhttp2connection_p.h>

#include <cstring>

using QtGrpc::StatusCode;

namespace {

constexpr auto kContentType = "application/grpc";
constexpr auto kGrpcStatus = "grpc-status";
constexpr auto kGrpcMessage = "grpc-message";
constexpr auto kHttpStatus = ":status";

QByteArray grpcFrame(QByteArrayView payload)
{
    QByteArray frame(5 + payload.size(), Qt::Uninitialized);
    frame[0] = 0;
    qToBigEndian<quint32>(static_cast<quint32>(payload.size()), frame.data() + 1);
    if (!payload.isEmpty())
        std::memcpy(frame.data() + 5, payload.data(), payload.size());
    return frame;
}

QString percentDecode(QByteArrayView value)
{
    QByteArray decoded;
    decoded.reserve(value.size());

    for (qsizetype i = 0; i < value.size(); ++i) {
        if (value[i] == '%' && i + 2 < value.size()) {
            const auto hex = value.mid(i + 1, 2);
            bool ok = false;
            const int byte = hex.toInt(&ok, 16);
            if (ok) {
                decoded.append(static_cast<char>(byte));
                i += 2;
                continue;
            }
        }
        decoded.append(value[i]);
    }

    return QString::fromUtf8(decoded);
}

} // namespace

class SpatialLocalChannel::Rpc : public QObject
{
public:
    Rpc(SpatialLocalChannel *channel, QGrpcOperationContext *operationContext,
        QByteArray message, QString authority, QObject *parent)
        : QObject(parent)
        , m_channel(channel)
        , m_context(operationContext)
        , m_message(std::move(message))
        , m_authority(std::move(authority))
    {
        connect(operationContext, &QGrpcOperationContext::cancelRequested, this,
                &Rpc::cancel);
        connect(operationContext, &QObject::destroyed, this, &Rpc::contextDestroyed);
    }

    ~Rpc() override
    {
        if (m_stream) {
            QHttp2Stream *stream = m_stream.data();
            m_stream = nullptr;
            delete stream;
        }
    }

    void start(QHttp2Connection *connection, bool ready)
    {
        if (m_finished || !m_context)
            return;

        auto stream = connection->createStream();
        if (stream.has_error()) {
            fail(StatusCode::Unavailable,
                 QStringLiteral("Unable to create an HTTP/2 stream"));
            return;
        }

        m_stream = stream.unwrap();
        connect(m_stream, &QHttp2Stream::headersReceived, this, &Rpc::headersReceived);
        connect(m_stream, &QHttp2Stream::dataReceived, this, &Rpc::dataReceived);
        connect(m_stream, &QHttp2Stream::errorOccurred, this, &Rpc::streamError);

        m_ready = ready;
        if (m_ready)
            sendInitialRequest();
    }

    void connectionReady()
    {
        if (m_finished || m_ready)
            return;
        m_ready = true;
        sendInitialRequest();
    }

private:
    friend class SpatialLocalChannel;

    void sendInitialRequest()
    {
        if (m_finished || !m_stream || !m_context || !m_ready)
            return;

        HPack::HttpHeader headers = {
            { ":authority", m_authority.toUtf8() },
            { ":method", "POST" },
            { ":path", QByteArray("/") + QByteArray(m_context->service()) + '/'
                           + QByteArray(m_context->method()) },
            { ":scheme", "http" },
            { "content-type", QByteArray(kContentType) },
            { "grpc-accept-encoding", "identity" },
            { "te", "trailers" },
            { "user-agent", "spatial-ui/0.1 qtgrpc-local" },
        };

        auto addMetadata = [&headers](const QMultiHash<QByteArray, QByteArray> &metadata) {
            for (auto it = metadata.cbegin(); it != metadata.cend(); ++it) {
                const QByteArray key = it.key().toLower();
                if (key.startsWith(':') || key.startsWith("grpc-")
                    || key == "content-type" || key == "te" || key == "user-agent") {
                    continue;
                }
                headers.emplace_back(key, it.value());
            }
        };
        addMetadata(m_channel->channelOptions().metadata(QtGrpc::MultiValue));
        addMetadata(m_context->callOptions().metadata(QtGrpc::MultiValue));

        if (!m_stream->sendHEADERS(headers, false)) {
            fail(StatusCode::Unavailable,
                 QStringLiteral("Unable to send HTTP/2 request headers"));
            return;
        }

        if (!m_stream->sendDATA(grpcFrame(m_message), true)) {
            fail(StatusCode::Unavailable, QStringLiteral("Unable to send the gRPC request"));
            return;
        }
        m_message.clear();
    }

    void headersReceived(const HPack::HttpHeader &headers, bool endStream)
    {
        if (m_finished)
            return;

        QMultiHash<QByteArray, QByteArray> metadata;
        std::optional<StatusCode> status;
        QString statusMessage;

        for (const auto &[name, value] : headers) {
            const QByteArray key = name.toLower();
            if (key == kHttpStatus) {
                bool ok = false;
                const int httpStatus = value.toInt(&ok);
                if (!ok || httpStatus != 200) {
                    fail(StatusCode::Unavailable,
                         QStringLiteral("Received HTTP/2 status: %1").arg(QString::fromLatin1(value)));
                    return;
                }
            } else if (key == kGrpcStatus) {
                bool ok = false;
                const int parsed = value.toInt(&ok);
                if (!ok || parsed < 0
                    || parsed > int(QtGrpcPrivate::StatusCodeCount)) {
                    fail(StatusCode::Unknown,
                         QStringLiteral("Received invalid gRPC status: %1")
                             .arg(QString::fromLatin1(value)));
                    return;
                }
                status = static_cast<StatusCode>(parsed);
            } else if (key == kGrpcMessage) {
                statusMessage = percentDecode(value);
            } else if (!key.startsWith(':') && !key.startsWith("grpc-")) {
                metadata.insert(key, value);
            }
        }

        if (!m_receivedInitialHeaders) {
            m_receivedInitialHeaders = true;
            if (m_context)
                m_context->setServerInitialMetadata(std::move(metadata));

            if (endStream) {
                // Trailers-only response.
                if (!status) {
                    fail(StatusCode::Internal,
                         QStringLiteral("Missing gRPC status in trailers"));
                    return;
                }
                finish(*status, statusMessage);
            }
            return;
        }

        if (m_context)
            m_context->setServerTrailingMetadata(std::move(metadata));

        if (!status) {
            fail(StatusCode::Internal, QStringLiteral("Missing gRPC status in trailers"));
            return;
        }

        finish(*status, statusMessage);
    }

    void dataReceived(const QByteArray &data, bool endStream)
    {
        if (m_finished)
            return;

        m_buffer.append(data);

        while (m_buffer.size() >= 5) {
            const quint8 flags = static_cast<quint8>(m_buffer[0]);
            const quint32 size = qFromBigEndian<quint32>(m_buffer.constData() + 1);
            if (m_buffer.size() < qsizetype(5 + size))
                break;

            const QByteArray payload = m_buffer.mid(5, size);
            m_buffer.remove(0, 5 + size);

            if (flags & 0x01) {
                fail(StatusCode::Internal,
                     QStringLiteral("Compressed gRPC responses are not supported"));
                return;
            }

            if (m_context)
                emit m_context->messageReceived(payload);
        }

        if (endStream) {
            if (!m_buffer.isEmpty()) {
                fail(StatusCode::DataLoss,
                     QStringLiteral("Unexpected end of stream with %1 bytes remaining")
                         .arg(m_buffer.size()));
                return;
            }
            // A well-behaved gRPC server sends trailers. If it ends the stream
            // directly after the message, treat it as a successful response.
            finish(StatusCode::Ok, {});
        }
    }

    void streamError(Http2::Http2Error errorCode, const QString &errorString)
    {
        Q_UNUSED(errorCode);
        fail(StatusCode::Unavailable,
             QStringLiteral("HTTP/2 stream error: %1").arg(errorString));
    }

    void cancel()
    {
        if (m_finished)
            return;

        if (m_stream && m_stream->state() != QHttp2Stream::State::Idle
            && m_stream->state() != QHttp2Stream::State::Closed) {
            m_stream->sendRST_STREAM(Http2::Http2Error::CANCEL);
        }
        finish(StatusCode::Cancelled, QStringLiteral("The operation was cancelled"));
    }

    void contextDestroyed()
    {
        m_context = nullptr;
        if (m_stream && m_stream->state() != QHttp2Stream::State::Idle
            && m_stream->state() != QHttp2Stream::State::Closed) {
            m_stream->sendRST_STREAM(Http2::Http2Error::CANCEL);
        }
        m_finished = true;
        m_channel->removeRpc(this);
        deleteLater();
    }

    void fail(StatusCode status, const QString &message)
    {
        if (m_finished)
            return;

        if (m_stream && m_stream->state() != QHttp2Stream::State::Idle
            && m_stream->state() != QHttp2Stream::State::Closed) {
            m_stream->sendRST_STREAM(Http2::Http2Error::CANCEL);
        }
        finish(status, message);
    }

    void finish(StatusCode status, const QString &message)
    {
        if (m_finished)
            return;
        m_finished = true;

        if (m_context) {
            emit m_context->finished(QGrpcStatus(status, message));
        }

        m_channel->removeRpc(this);
        deleteLater();
    }

    SpatialLocalChannel *m_channel = nullptr;
    QPointer<QGrpcOperationContext> m_context;
    QByteArray m_message;
    QString m_authority;
    QPointer<QHttp2Stream> m_stream;
    QByteArray m_buffer;
    bool m_ready = false;
    bool m_receivedInitialHeaders = false;
    bool m_finished = false;
};

SpatialLocalChannel::SpatialLocalChannel(QString socketPath, QString authority, QObject *parent)
    : QObject(parent)
    , QAbstractGrpcChannel()
    , m_socketPath(std::move(socketPath))
    , m_authority(std::move(authority))
    , m_socket(new QLocalSocket(this))
    , m_serializer(std::make_shared<QProtobufSerializer>())
{
    connect(m_socket, &QLocalSocket::connected, this, [this] {
        m_connection = QHttp2Connection::createDirectConnection(
            m_socket, QHttp2Configuration{});

        if (!m_connection) {
            failAll(QStringLiteral("Unable to create an HTTP/2 connection"));
            return;
        }

        connect(m_socket, &QLocalSocket::readyRead, m_connection,
                &QHttp2Connection::handleReadyRead);
        connect(m_connection, &QHttp2Connection::settingsFrameReceived, this, [this] {
            if (m_ready)
                return;
            m_ready = true;
            const auto rpcs = m_rpcs;
            for (Rpc *rpc : rpcs)
                rpc->connectionReady();
        });
        connect(m_connection, &QHttp2Connection::errorOccurred, this,
                [this](Http2::Http2Error errorCode, const QString &errorString) {
                    Q_UNUSED(errorCode);
                    failAll(QStringLiteral("HTTP/2 connection error: %1").arg(errorString));
                });
        connect(m_connection, &QHttp2Connection::connectionClosed, this, [this] {
                    failAll(QStringLiteral("The daemon closed the HTTP/2 connection"));
                });

        startPendingRpcs();
    });

    connect(m_socket, &QLocalSocket::errorOccurred, this,
            [this](QLocalSocket::LocalSocketError error) {
                Q_UNUSED(error);
                failAll(QStringLiteral("Network error occurred: %1")
                            .arg(m_socket->errorString()));
            });

    m_socket->connectToServer(m_socketPath);
}

SpatialLocalChannel::~SpatialLocalChannel()
{
    const auto rpcs = std::exchange(m_rpcs, {});
    for (Rpc *rpc : rpcs)
        delete rpc;
    m_pending.clear();

    if (m_socket) {
        m_socket->disconnect(this);
        delete m_connection;
        m_connection = nullptr;
    }
}

std::shared_ptr<QAbstractProtobufSerializer> SpatialLocalChannel::serializer() const
{
    return m_serializer;
}

void SpatialLocalChannel::call(QGrpcOperationContext *operationContext, QByteArray &&messageData)
{
    startRpc(operationContext, std::move(messageData));
}

void SpatialLocalChannel::serverStream(QGrpcOperationContext *operationContext,
                                       QByteArray &&messageData)
{
    startRpc(operationContext, std::move(messageData));
}

void SpatialLocalChannel::clientStream(QGrpcOperationContext *operationContext,
                                       QByteArray &&messageData)
{
    Q_UNUSED(messageData);
    QTimer::singleShot(0, operationContext, [operationContext] {
        emit operationContext->finished(
            QGrpcStatus(StatusCode::Unimplemented,
                        QStringLiteral("Client streaming is not implemented")));
    });
}

void SpatialLocalChannel::bidiStream(QGrpcOperationContext *operationContext,
                                     QByteArray &&messageData)
{
    Q_UNUSED(messageData);
    QTimer::singleShot(0, operationContext, [operationContext] {
        emit operationContext->finished(
            QGrpcStatus(StatusCode::Unimplemented,
                        QStringLiteral("Bidirectional streaming is not implemented")));
    });
}

void SpatialLocalChannel::startRpc(QGrpcOperationContext *operationContext,
                                   QByteArray &&messageData)
{
    if (m_failed) {
        const QString message = m_failureMessage;
        QTimer::singleShot(0, operationContext, [operationContext, message] {
            emit operationContext->finished(QGrpcStatus(StatusCode::Unavailable, message));
        });
        return;
    }

    if (!m_connection) {
        m_pending.append({ operationContext, std::move(messageData) });
        return;
    }

    auto *rpc = new Rpc(this, operationContext, std::move(messageData), m_authority, this);
    m_rpcs.append(rpc);
    rpc->start(m_connection, m_ready);
}

void SpatialLocalChannel::startPendingRpcs()
{
    if (!m_connection)
        return;

    const auto pending = std::exchange(m_pending, {});
    for (const auto &[context, data] : pending) {
        if (context)
            startRpc(context, QByteArray(data));
    }
}

void SpatialLocalChannel::failAll(const QString &message)
{
    if (m_failed)
        return;
    m_failed = true;
    m_failureMessage = message;

    const auto pending = std::exchange(m_pending, {});
    for (const auto &[context, data] : pending) {
        Q_UNUSED(data);
        if (!context)
            continue;
        QTimer::singleShot(0, context, [context, message] {
            emit context->finished(QGrpcStatus(StatusCode::Unavailable, message));
        });
    }

    const auto rpcs = std::exchange(m_rpcs, {});
    for (Rpc *rpc : rpcs)
        rpc->fail(StatusCode::Unavailable, message);
}

void SpatialLocalChannel::removeRpc(Rpc *rpc)
{
    m_rpcs.removeAll(rpc);
}
