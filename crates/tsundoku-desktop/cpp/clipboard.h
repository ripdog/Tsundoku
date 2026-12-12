#pragma once

#include <QtCore/QString>

// Puts `text` on the clipboard marked as a secret, so clipboard managers and
// clipboard history leave it out (see clipboard.cpp for which hints).
void copySecretText(const QString& text);
