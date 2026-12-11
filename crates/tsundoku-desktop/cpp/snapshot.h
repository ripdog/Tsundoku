#pragma once

#include <QtCore/QObject>
#include <QtCore/QString>

// Saves an image of a QQuickWindow (development aid; see Backend::snapshot).
bool saveWindowSnapshot(QObject* window, const QString& path);
