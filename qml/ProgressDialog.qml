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
    property bool showDetails: true
    property real doneBytes: 0
    property real totalBytes: 0
    property real speedBytes: 0
    property int etaSeconds: -1
    property real indeterminatePos: 0
    property bool cancelRequested: false
    function formatBytes(bytes) {
        if (bytes === undefined || bytes === null || bytes < 0) return "0 B";
        var units = ["B", "KiB", "MiB", "GiB", "TiB", "PiB"];
        var value = Number(bytes);
        var unit = 0;
        while (value >= 1024 && unit < units.length - 1) { value /= 1024; ++unit; }
        var digits = unit === 0 || value >= 100 ? 0 : 1;
        return value.toFixed(digits) + " " + units[unit];
    }
    function pad2(value) {
        return value < 10 ? "0" + value : String(value);
    }
    function formatDuration(seconds) {
        var value = Math.max(0, Math.round(seconds));
        var hours = Math.floor(value / 3600);
        var minutes = Math.floor((value % 3600) / 60);
        var secs = value % 60;
        return hours > 0 ? hours + ":" + pad2(minutes) + ":" + pad2(secs) : pad2(minutes) + ":" + pad2(secs);
    }

    modal: true
    title: App.progress_title
    visible: App.progress_active
    closePolicy: Popup.NoAutoClose
    standardButtons: Dialog.NoButton
    anchors.centerIn: Overlay.overlay
    width: Math.min(540, Overlay.overlay ? Overlay.overlay.width - 40 : 500)

    onVisibleChanged: {
        if (visible) {
            cancelRequested = false;
            label = "";
            percent = 0;
            hasTotal = false;
            doneBytes = 0;
            totalBytes = 0;
            speedBytes = 0;
            etaSeconds = -1;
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
            dialog.doneBytes = Number(state.done) || 0;
            dialog.totalBytes = Number(state.total) || 0;
            dialog.speedBytes = Number(state.speedBytesPerSecond) || 0;
            dialog.etaSeconds = (state.etaSeconds === null || state.etaSeconds === undefined) ? -1 : Number(state.etaSeconds);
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
            visible: dialog.showDetails && dialog.hasTotal
            Layout.fillWidth: true
            spacing: 12
            Label {
                Layout.fillWidth: true
                text: dialog.percent + "% · " + dialog.formatBytes(dialog.doneBytes) + " / " + dialog.formatBytes(dialog.totalBytes)
            }
            Label {
                text: dialog.speedBytes > 0
                    ? I18n.fmt("progress.speed_arg1", [dialog.formatBytes(dialog.speedBytes)])
                    : I18n.t("progress.calculating")
            }
            Label {
                text: I18n.fmt("progress.remaining_arg1", [
                    dialog.etaSeconds >= 0 ? dialog.formatDuration(dialog.etaSeconds) : I18n.t("progress.calculating")
                ])
            }
        }
        RowLayout {
            Layout.fillWidth: true
            Item { Layout.fillWidth: true }
            Button {
                text: I18n.m("main.cancel", "C")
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
