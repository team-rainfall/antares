#pragma once

#include <QString>

// Small platform integration helpers that are not exposed by cxx-qt-lib.
// The frontend itself (windows, dialogs, models, workflows) lives in QML.
QString antaresClipboardLocalPaths();
void antaresSetClipboardPaths(const QString &pathsJson);
void antaresStartFileDrag(const QString &pathsJson);
bool antaresOpenFile(const QString &path);
void antaresInstallTableWheelFilter();
void antaresInstallLogHandler();
bool antaresShellThumbnail(const QString &input, const QString &output);
bool antaresShellIcon(const QString &name, const QString &output);
bool antaresEnsureMainWindow();
void antaresShowStartupError();
