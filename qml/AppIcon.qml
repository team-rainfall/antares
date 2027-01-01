import QtQuick
import QtQuick.Controls.impl

// Renders an icon from the desktop icon theme on Linux, falling back to the
// bundled qrc asset whenever the theme does not provide that icon name.
IconImage {
    id: root
    property string themeIcon: ""
    name: Qt.platform.os === "linux" ? themeIcon : ""
}
