import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import "I18n.js" as I18n

Dialog {
    id: viewer
    property string fileUrl: ""
    property string imageName: ""
    property real zoom: 1.0
    property bool fitting: true
    property bool loadFailed: false

    modal: true
    standardButtons: Dialog.NoButton
    anchors.centerIn: Overlay.overlay
    width: Math.min(900, Overlay.overlay ? Overlay.overlay.width - 60 : 850)
    height: Math.min(680, Overlay.overlay ? Overlay.overlay.height - 60 : 620)
    closePolicy: Popup.CloseOnEscape

    function openImage(url, name) {
        fileUrl = url;
        imageName = name || "";
        zoom = 1.0;
        fitting = true;
        loadFailed = false;
        title = I18n.fmt("viewer.arg1_image_viewer", [imageName]);
        open();
        Qt.callLater(fitImage);
    }
    function fitImage() {
        if (!image.implicitWidth || !image.implicitHeight) return;
        fitting = true;
        var availableWidth = Math.max(1, flick.width - 4);
        var availableHeight = Math.max(1, flick.height - 4);
        zoom = Math.max(0.0001, Math.min(1.0, Math.min(availableWidth / image.implicitWidth, availableHeight / image.implicitHeight)));
    }
    function zoomBy(factor) {
        fitting = false;
        zoom = Math.max(0.0001, Math.min(32.0, zoom * factor));
    }
    function actualSize() {
        fitting = false;
        zoom = 1.0;
    }

    contentItem: ColumnLayout {
        spacing: 8
        RowLayout {
            Layout.fillWidth: true
            spacing: 4
            ToolButton {
                text: I18n.m("viewer.zoom_out", "O")
                icon.name: I18n.themeIcon("zoom-out")
                icon.source: "qrc:/icons/zoom-out.svg"
                icon.color: palette.buttonText
                display: AbstractButton.TextBesideIcon
                onClicked: viewer.zoomBy(0.8)
            }
            ToolButton {
                text: I18n.m("viewer.zoom_in", "I")
                icon.name: I18n.themeIcon("zoom-in")
                icon.source: "qrc:/icons/zoom-in.svg"
                icon.color: palette.buttonText
                display: AbstractButton.TextBesideIcon
                onClicked: viewer.zoomBy(1.25)
            }
            ToolButton {
                text: I18n.m("viewer.fit_to_window", "F")
                icon.name: I18n.themeIcon("zoom-fit-best")
                icon.source: "qrc:/icons/fit.svg"
                icon.color: palette.buttonText
                display: AbstractButton.TextBesideIcon
                onClicked: viewer.fitImage()
            }
            ToolButton {
                text: I18n.m("viewer.actual_size", "A")
                icon.name: I18n.themeIcon("zoom-original")
                icon.source: "qrc:/icons/actual.svg"
                icon.color: palette.buttonText
                display: AbstractButton.TextBesideIcon
                onClicked: viewer.actualSize()
            }
            Item { Layout.fillWidth: true }
            Label {
                text: (viewer.zoom * 100).toFixed(viewer.zoom < 0.1 ? 1 : 0) + "%"
            }
        }
        Rectangle {
            Layout.fillWidth: true
            Layout.fillHeight: true
            color: "#303236"
            clip: true
            border.color: palette.mid

            Flickable {
                id: flick
                anchors.fill: parent
                anchors.margins: 1
                contentWidth: Math.max(width, image.implicitWidth * viewer.zoom)
                contentHeight: Math.max(height, image.implicitHeight * viewer.zoom)
                boundsBehavior: Flickable.StopAtBounds
                flickableDirection: Flickable.AutoFlickIfNeeded
                interactive: viewer.zoom > 1.0 || image.implicitWidth * viewer.zoom > width || image.implicitHeight * viewer.zoom > height
                onWidthChanged: if (viewer.fitting) Qt.callLater(viewer.fitImage)
                onHeightChanged: if (viewer.fitting) Qt.callLater(viewer.fitImage)

                Image {
                    id: image
                    x: Math.max(0, (flick.width - width) / 2)
                    y: Math.max(0, (flick.height - height) / 2)
                    width: implicitWidth * viewer.zoom
                    height: implicitHeight * viewer.zoom
                    source: viewer.fileUrl
                    asynchronous: true
                    cache: false
                    smooth: true
                    fillMode: Image.PreserveAspectFit
                    onStatusChanged: {
                        if (status === Image.Ready && viewer.fitting) Qt.callLater(viewer.fitImage);
                        viewer.loadFailed = (status === Image.Error);
                    }
                }
                WheelHandler {
                    onWheel: function(event) {
                        if (event.angleDelta.y === 0) return;
                        viewer.zoomBy(event.angleDelta.y > 0 ? 1.25 : 0.8);
                    }
                }
            }
            Label {
                anchors.centerIn: parent
                visible: viewer.loadFailed
                color: "white"
                text: I18n.t("main.could_not_open_image")
            }
        }
    }
    Shortcut { sequence: "0"; onActivated: viewer.fitImage() }
    Shortcut { sequence: "1"; onActivated: viewer.actualSize() }
    Shortcut { sequences: [StandardKey.ZoomIn]; onActivated: viewer.zoomBy(1.25) }
    Shortcut { sequences: [StandardKey.ZoomOut]; onActivated: viewer.zoomBy(0.8) }
}
