import QtQuick

// Windows uses the native Shell thumbnail provider (in the Rust controller),
// so this stub only satisfies the QML type referenced by Main.qml.
Item {
    signal thumbnailReady(string fullPath, string thumbnailPath)
    signal thumbnailFailed(string fullPath)

    function enqueue(item) {}
    function clear() {}
}
