#include "qt_helpers.h"

#include <QClipboard>
#include <QDebug>
#include <QDrag>
#include <QEvent>
#include <QFile>
#include <QGuiApplication>
#include <QImage>
#include <QJsonArray>
#include <QJsonDocument>
#include <QMetaObject>
#include <QMimeData>
#include <QQuickWindow>
#include <QScreen>
#include <QTimer>
#include <QUrl>
#include <QVariant>
#include <QWheelEvent>
#include <QWindow>

#ifdef Q_OS_WIN
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <windows.h>
#include <ole2.h>
#include <shlobj.h>
#include <shobjidl.h>
#endif

QString antaresClipboardLocalPaths()
{
    QJsonArray paths;
    if (auto *clipboard = QGuiApplication::clipboard()) {
        const auto *mime = clipboard->mimeData();
        if (mime) {
            for (const auto &url : mime->urls()) {
                if (url.isLocalFile())
                    paths.append(url.toLocalFile());
            }
        }
    }
    return QString::fromUtf8(QJsonDocument(paths).toJson(QJsonDocument::Compact));
}

namespace {

void antaresLogMessageHandler(QtMsgType type, const QMessageLogContext &context, const QString &message)
{
    const QString path = QString::fromLocal8Bit(qgetenv("ANTARES_LOG_FILE"));
    if (path.isEmpty())
        return;
    QFile file(path);
    if (!file.open(QIODevice::WriteOnly | QIODevice::Append))
        return;
    file.write(qFormatLogMessage(type, context, message).toLocal8Bit());
    file.write("\n");
}

} // namespace

void antaresInstallLogHandler()
{
    if (!qEnvironmentVariableIsEmpty("ANTARES_LOG_FILE"))
        qInstallMessageHandler(antaresLogMessageHandler);
}

namespace {

void ensureWindowOnAvailableScreen(QWindow *window)
{
    if (!window)
        return;
    QScreen *screen = nullptr;
    if (window->screen())
        screen = window->screen();
    if (!screen)
        screen = QGuiApplication::screenAt(window->geometry().center());
    if (!screen)
        screen = QGuiApplication::primaryScreen();
    if (screen) {
        const QRect available = screen->availableGeometry();
        QRect geometry = window->geometry();
        if (geometry.width() < 320 || geometry.height() < 200)
            geometry.setSize(QSize(1080, 700));
        const int visibleMargin = 80;
        const bool offScreen =
            geometry.right() < available.left() + visibleMargin
            || geometry.left() > available.right() - visibleMargin
            || geometry.bottom() < available.top() + visibleMargin
            || geometry.top() > available.bottom() - visibleMargin;
        if (offScreen)
            geometry.moveCenter(available.center());
        if (geometry.left() < available.left())
            geometry.moveLeft(available.left());
        if (geometry.top() < available.top())
            geometry.moveTop(available.top());
        if (geometry.right() > available.right())
            geometry.moveRight(available.right());
        if (geometry.bottom() > available.bottom())
            geometry.moveBottom(available.bottom());
        if (geometry != window->geometry())
            window->setGeometry(geometry);
    }
    if (window->windowState() & Qt::WindowMinimized)
        window->showNormal();
    else
        window->show();
    window->raise();
    window->requestActivate();
#ifdef Q_OS_WIN
    if (auto winId = reinterpret_cast<HWND>(window->winId())) {
        ShowWindow(winId, SW_SHOWNORMAL);
        SetForegroundWindow(winId);
    }
#endif
}

} // namespace

bool antaresEnsureMainWindow()
{
    bool found = false;
    const auto windows = QGuiApplication::topLevelWindows();
    for (QWindow *window : windows) {
        if (!window || !qobject_cast<QQuickWindow *>(window))
            continue;
        found = true;
        ensureWindowOnAvailableScreen(window);
        QTimer::singleShot(0, window, [window]() {
            if (window)
                ensureWindowOnAvailableScreen(window);
        });
    }
    return found;
}

void antaresShowStartupError()
{
#ifdef Q_OS_WIN
    MessageBoxW(nullptr,
        L"Rainfall Antares could not create its main window. Please reinstall the application or check the Qt runtime files.",
        L"Rainfall Antares", MB_OK | MB_ICONERROR);
#else
    qCritical("Rainfall Antares could not create its main window.");
#endif
}

bool antaresVideoThumbnail(const QString &input, const QString &output)
{
#ifdef Q_OS_WIN
    const HRESULT initResult = CoInitializeEx(nullptr, COINIT_APARTMENTTHREADED);
    const bool initialized = SUCCEEDED(initResult);
    bool success = false;
    IShellItem *item = nullptr;
    const HRESULT itemResult = SHCreateItemFromParsingName(
        reinterpret_cast<LPCWSTR>(input.utf16()), nullptr,
        IID_IShellItem, reinterpret_cast<void **>(&item));
    if (SUCCEEDED(itemResult) && item) {
        IShellItemImageFactory *factory = nullptr;
        const HRESULT factoryResult = item->QueryInterface(
            IID_IShellItemImageFactory, reinterpret_cast<void **>(&factory));
        if (SUCCEEDED(factoryResult) && factory) {
            HBITMAP bitmap = nullptr;
            SIZE size{160, 90};
            const DWORD flags = SIIGBF_RESIZETOFIT | SIIGBF_THUMBNAILONLY;
            if (SUCCEEDED(factory->GetImage(size, flags, &bitmap)) && bitmap) {
                QImage image = QImage::fromHBITMAP(bitmap);
                DeleteObject(bitmap);
                if (!image.isNull()) {
                    image = image.scaled(160, 90, Qt::KeepAspectRatio, Qt::SmoothTransformation);
                    const QImage converted = image.convertToFormat(QImage::Format_ARGB32);
                    const QRgb first = converted.pixel(0, 0);
                    bool varied = false;
                    const int step = qMax(1, qMin(converted.width(), converted.height()) / 16);
                    for (int y = 0; y < converted.height() && !varied; y += step) {
                        for (int x = 0; x < converted.width(); x += step) {
                            if (converted.pixel(x, y) != first) {
                                varied = true;
                                break;
                            }
                        }
                    }
                    if (varied)
                        success = image.save(output, "PNG");
                }
            }
            factory->Release();
        }
        item->Release();
    }
    if (initialized)
        CoUninitialize();
    return success;
#else
    Q_UNUSED(input);
    Q_UNUSED(output);
    return false;
#endif
}

void antaresSetClipboardPaths(const QString &pathsJson)
{
    auto *clipboard = QGuiApplication::clipboard();
    if (!clipboard)
        return;
    const auto document = QJsonDocument::fromJson(pathsJson.toUtf8());
    QList<QUrl> urls;
    for (const auto &value : document.array()) {
        QString path = value.toString();
#ifdef Q_OS_WIN
        path.replace(QLatin1Char('\\'), QLatin1Char('/'));
#endif
        urls.append(QUrl::fromLocalFile(path));
    }
    auto *mime = new QMimeData;
    mime->setUrls(urls);
    mime->setData(QStringLiteral("application/x-kde-cutselection"), QByteArrayLiteral("0"));
    clipboard->setMimeData(mime);
#ifdef Q_OS_WIN
    // Make the CF_HDROP clipboard data survive after the application exits,
    // so files copied from an archive can still be pasted in Explorer.
    OleFlushClipboard();
#endif
}

void antaresStartFileDrag(const QString &pathsJson)
{
    const auto document = QJsonDocument::fromJson(pathsJson.toUtf8());
    QList<QUrl> urls;
    for (const auto &value : document.array()) {
        const QString path = value.toString();
        if (!path.isEmpty())
            urls.append(QUrl::fromLocalFile(path));
    }
    if (urls.isEmpty())
        return;
    // The staging request is asynchronous; do not start a drag if the user
    // already released the mouse button while files were being extracted.
    if (!(QGuiApplication::mouseButtons() & Qt::LeftButton))
        return;
    QWindow *source = QGuiApplication::focusWindow();
    if (!source) {
        for (QWindow *window : QGuiApplication::topLevelWindows()) {
            if (window && window->isVisible()) {
                source = window;
                break;
            }
        }
    }
    if (!source)
        return;
    auto *mime = new QMimeData;
    mime->setUrls(urls);
    mime->setData(QStringLiteral("application/x-kde-cutselection"), QByteArrayLiteral("0"));
    QDrag drag(source);
    drag.setMimeData(mime);
    drag.exec(Qt::CopyAction, Qt::CopyAction);
}


namespace {

class AntaresTableWheelFilter final : public QObject
{
public:
    explicit AntaresTableWheelFilter(QObject *parent = nullptr)
        : QObject(parent)
    {
    }

protected:
    bool eventFilter(QObject *watched, QEvent *event) override
    {
        if (event->type() != QEvent::Wheel)
            return false;
        auto *wheel = static_cast<QWheelEvent *>(event);
        const QPointF position = wheel->globalPosition();
        if (wheel->modifiers().testFlag(Qt::ControlModifier)) {
            QVariant handled(false);
            const bool invoked = QMetaObject::invokeMethod(
                watched, "handleTableWheel", Qt::DirectConnection,
                Q_RETURN_ARG(QVariant, handled),
                Q_ARG(QVariant, QVariant(position.x())),
                Q_ARG(QVariant, QVariant(position.y())),
                Q_ARG(QVariant, QVariant(wheel->angleDelta().y())));
            if (invoked && handled.toBool()) {
                wheel->accept();
                return true;
            }
            return false;
        }
        const QPoint delta = wheel->angleDelta();
        const bool shift = wheel->modifiers().testFlag(Qt::ShiftModifier);
        if (delta.x() == 0 && !shift)
            return false;
        QVariant handled(false);
        const bool invoked = QMetaObject::invokeMethod(
            watched, "handleTableWheelPan", Qt::DirectConnection,
            Q_RETURN_ARG(QVariant, handled),
            Q_ARG(QVariant, QVariant(position.x())),
            Q_ARG(QVariant, QVariant(position.y())),
            Q_ARG(QVariant, QVariant(delta.x())),
            Q_ARG(QVariant, QVariant(delta.y())),
            Q_ARG(QVariant, shift));
        if (invoked && handled.toBool()) {
            wheel->accept();
            return true;
        }
        return false;
    }
};

void installFilterOnWindow(QObject *filter, QWindow *window)
{
    if (!window || !qobject_cast<QQuickWindow *>(window))
        return;
    if (window->property("_antaresTableWheelFilter").toBool())
        return;
    window->setProperty("_antaresTableWheelFilter", true);
    window->installEventFilter(filter);
}

} // namespace

void antaresInstallTableWheelFilter()
{
    static AntaresTableWheelFilter *filter = nullptr;
    if (filter)
        return;
    filter = new AntaresTableWheelFilter(qApp);
    for (QWindow *window : QGuiApplication::topLevelWindows())
        installFilterOnWindow(filter, window);
    AntaresTableWheelFilter *instance = filter;
    QObject::connect(qApp, &QGuiApplication::focusWindowChanged, filter, [instance](QWindow *window) {
        installFilterOnWindow(instance, window);
    });
}
