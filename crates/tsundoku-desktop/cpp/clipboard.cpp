#include "clipboard.h"

#include <QtCore/QByteArray>
#include <QtCore/QMimeData>
#include <QtGui/QClipboard>
#include <QtGui/QGuiApplication>

void copySecretText(const QString& text)
{
    auto* mime = new QMimeData;
    mime->setText(text);
    // KDE (Klipper) and clipboard managers that follow it: don't keep this in history.
    mime->setData(QStringLiteral("x-kde-passwordManagerHint"), QByteArrayLiteral("secret"));
    // Windows: keep it out of clipboard history, cloud clipboard and monitoring apps.
    const QByteArray no(4, '\0'); // DWORD 0
    mime->setData(QStringLiteral("application/x-qt-windows-mime;value=\"ExcludeClipboardContentFromMonitorProcessing\""), QByteArray());
    mime->setData(QStringLiteral("application/x-qt-windows-mime;value=\"CanIncludeInClipboardHistory\""), no);
    mime->setData(QStringLiteral("application/x-qt-windows-mime;value=\"CanUploadToCloudClipboard\""), no);
    // The clipboard takes ownership of `mime`.
    QGuiApplication::clipboard()->setMimeData(mime);
}

void copyText(const QString& text)
{
    QGuiApplication::clipboard()->setText(text);
}
