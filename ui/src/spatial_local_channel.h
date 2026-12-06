#pragma once

#include <QList>
#include <QObject>
#include <QPair>
#include <QPointer>
#include <QString>

#include <QtGrpc/qabstractgrpcchannel.h>

#include <memory>

class QLocalSocket;
class QHttp2Connection;
class QGrpcOperationContext;
class QProtobufSerializer;

/// QtGrpc channel for a daemon listening on a Unix domain socket.
///
/// `QGrpcHttp2Channel` derives the HTTP/2 `:authority` pseudo-header from the
/// URL host, while it uses `host + path` as the `QLocalSocket` server name. A
/// Unix socket URL therefore either has an empty authority (rejected by tonic)
/// or a non-empty host that corrupts the socket path.
///
/// This channel connects `QLocalSocket` directly to the filesystem path and
/// sends a valid `:authority` value. The generated QtGrpc client and the
/// regular `QGrpcCallReply` / `QGrpcServerStream` APIs are used unchanged.
class SpatialLocalChannel final : public QObject, public QAbstractGrpcChannel
{
public:
    explicit SpatialLocalChannel(QString socketPath, QString authority = QStringLiteral("localhost"),
                                 QObject *parent = nullptr);
    ~SpatialLocalChannel() override;

    [[nodiscard]] QString socketPath() const { return m_socketPath; }
    [[nodiscard]] QString authority() const { return m_authority; }

private:
    [[nodiscard]] std::shared_ptr<QAbstractProtobufSerializer> serializer() const override;

    void call(QGrpcOperationContext *operationContext, QByteArray &&messageData) override;
    void serverStream(QGrpcOperationContext *operationContext, QByteArray &&messageData) override;
    void clientStream(QGrpcOperationContext *operationContext, QByteArray &&messageData) override;
    void bidiStream(QGrpcOperationContext *operationContext, QByteArray &&messageData) override;

    class Rpc;

    void startRpc(QGrpcOperationContext *operationContext, QByteArray &&messageData);
    void startPendingRpcs();
    void failAll(const QString &message);
    void removeRpc(Rpc *rpc);

    QString m_socketPath;
    QString m_authority;
    QLocalSocket *m_socket = nullptr;
    QHttp2Connection *m_connection = nullptr;
    bool m_ready = false;
    bool m_failed = false;
    QString m_failureMessage;
    std::shared_ptr<QProtobufSerializer> m_serializer;
    QList<Rpc *> m_rpcs;
    QList<QPair<QPointer<QGrpcOperationContext>, QByteArray>> m_pending;
};
