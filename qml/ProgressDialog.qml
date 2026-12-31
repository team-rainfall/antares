import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import io.github.rainfallworks.Antares
import "I18n.js" as I18n

Dialog {
    id: dialog
    property string label: ""
    property int percent: 0
    property bool hasTotal: false
    property real indeterminatePos: 0
    property bool cancelRequested: false

    modal: true
    title: App.progress_title
    visible: App.progress_active
    closePolicy: Popup.NoAutoClose
    standardButtons: Dialog.NoButton
    anchors.centerIn: Overlay.overlay
    width: Math.min(460, Overlay.overlay ? Overlay.overlay.width - 40 : 420)

    onVisibleChanged: {
        if (visible) {
            cancelRequested = false;
            label = "";
            percent = 0;
            hasTotal = false;
            indeterminatePos = 0;
            timer.restart();
        } else {
            timer.stop();
        }
    }

    Timer {
        id: timer
        interval: 120
        repeat: true
        onTriggered: {
            var state = JSON.parse(App.current_progress());
            if (!state.found) return;
            if (state.label) dialog.label = state.label;
            dialog.hasTotal = state.total > 0;
            if (state.total > 0) {
                dialog.percent = Math.max(0, Math.min(100, Math.floor(state.done * 100 / state.total)));
            } else {
                dialog.percent = 0;
            }
        }
    }

    contentItem: ColumnLayout {
        spacing: 12
        Label {
            Layout.fillWidth: true
            text: dialog.label && dialog.label !== dialog.title ? (dialog.title + " — " + dialog.label) : dialog.title
            elide: Text.ElideMiddle
        }
        Rectangle {
            Layout.fillWidth: true
            Layout.preferredHeight: 14
            radius: 7
            color: palette.mid
            border.color: palette.dark
            border.width: 1
            clip: true
            Rectangle {
                visible: dialog.hasTotal
                x: 1
                y: 1
                height: parent.height - 2
                radius: Math.max(0, height / 2)
                width: Math.max(0, (parent.width - 2) * Math.max(0, Math.min(100, dialog.percent)) / 100)
                color: palette.highlight
            }
            Rectangle {
                id: indeterminateBar
                visible: !dialog.hasTotal
                y: 1
                height: parent.height - 2
                radius: Math.max(0, height / 2)
                width: Math.max(24, parent.width * 0.34)
                x: -width + (parent.width + width) * dialog.indeterminatePos
                color: palette.highlight
            }
        }
        RowLayout {
            Layout.fillWidth: true
            Item { Layout.fillWidth: true }
            Button {
                text: I18n.t("main.cancel")
                enabled: !dialog.cancelRequested
                onClicked: {
                    dialog.cancelRequested = true;
                    App.cancel_current_job();
                }
            }
        }
    }

    NumberAnimation on indeterminatePos {
        running: dialog.visible && !dialog.hasTotal
        from: 0
        to: 1
        duration: 1400
        loops: Animation.Infinite
    }
}
