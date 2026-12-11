#include "snapshot.h"

#include <QtGui/QImage>
#include <QtQuick/QQuickWindow>

bool saveWindowSnapshot(QObject* window, const QString& path)
{
    auto* quickWindow = qobject_cast<QQuickWindow*>(window);
    return quickWindow && quickWindow->grabWindow().save(path);
}
