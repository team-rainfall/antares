import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import io.github.rainfallworks.Antares
import "I18n.js" as I18n

Dialog {
    id: dialog
    property string windowTitle: ""
    property bool running: false
    property bool cancelRequested: false
    property bool success: false
    property bool cancelled: false
    property real done: 0
    property real total: 0
    property string currentEntry: ""
    property string logText: ""
    readonly property int percent: total > 0 ? Math.floor(done * 100 / total) : 0

    modal: true
    title: dialog.windowTitle
    standardButtons: Dialog.NoButton
    anchors.centerIn: Overlay.overlay
    width: Math.min(620, Overlay.overlay ? Overlay.overlay.width - 40 : 580)
    height: Math.min(420, Overlay.overlay ? Overlay.overlay.height - 40 : 380)
    closePolicy: dialog.running ? Popup.NoAutoClose : Popup.CloseOnEscape

    function startTest(path) {
        windowTitle = I18n.fmt("test.title_arg1", [App.file_name(path)]);
        running = true;
        cancelRequested = false;
        success = false;
        cancelled = false;
        done = 0;
        total = 0;
        currentEntry = "";
        logText = "";
        open();
    }

    function errorLine(error) {
        var kind = error && error.kind ? String(error.kind) : "error";
        var label = I18n.t("test.error_generic");
        if (kind === "crc") label = I18n.t("test.error_crc");
        else if (kind === "truncated") label = I18n.t("test.error_truncated");
        var path = error && error.path ? String(error.path) : "";
        var detail = error && error.detail ? String(error.detail) : "";
        var line = path ? (path + " - " + label) : label;
        if (detail && detail !== label && kind !== "crc") line += ": " + detail;
        return line;
    }

    function finishTest(response) {
        running = false;
        cancelRequested = false;
        currentEntry = "";
        var lines = [];
        var errors = response && Array.isArray(response.errors) ? response.errors : [];
        if (response && response.cancelled) {
            cancelled = true;
            success = false;
            lines.push(I18n.t("test.cancelled"));
        } else if (response && response.ok) {
            success = true;
            cancelled = false;
            lines.push(I18n.fmt("test.success_arg1", [String(response.testedEntries || 0)]));
        } else {
            success = false;
            cancelled = false;
            for (var i = 0; i < errors.length; ++i) lines.push(errorLine(errors[i]));
            if (lines.length === 0) lines.push(I18n.t("test.error_generic"));
            lines.push(I18n.t("test.failed"));
        }
        logText = lines.join("\n");
    }

    Timer {
        interval: 100
        repeat: true
        running: dialog.running
        onTriggered: {
            var state = {};
            try { state = JSON.parse(App.current_progress() || "{}"); } catch (error) { state = {}; }
            if (!state.found) return;
            dialog.done = Number(state.done) || 0;
            dialog.total = Number(state.total) || 0;
            if (state.label && String(state.label) !== I18n.t("main.testing_archive_ellipsis")) {
                dialog.currentEntry = String(state.label);
            }
        }
    }

    contentItem: ColumnLayout {
        spacing: 10

        RowLayout {
            Layout.fillWidth: true
            spacing: 10
            Label {
                text: dialog.percent + "%"
                Layout.preferredWidth: 48
            }
            Label {
                Layout.fillWidth: true
                horizontalAlignment: Text.AlignRight
                text: dialog.currentEntry
                elide: Text.ElideMiddle
                visible: dialog.running && text.length > 0
            }
        }
        ProgressBar {
            Layout.fillWidth: true
            from: 0
            to: dialog.total > 0 ? dialog.total : 1
            value: dialog.total > 0 ? dialog.done : 0
            indeterminate: dialog.running && dialog.total <= 0
        }

        Rectangle {
            Layout.fillWidth: true
            Layout.fillHeight: true
            color: palette.base
            border.color: palette.mid
            border.width: 1
            radius: 3

            ScrollView {
                id: logScroll
                anchors.fill: parent
                anchors.margins: 6
                clip: true

                TextArea {
                    id: logArea
                    width: logScroll.availableWidth
                    text: dialog.logText
                    readOnly: true
                    selectByMouse: true
                    wrapMode: TextEdit.Wrap
                    textFormat: TextEdit.PlainText
                    background: null
                    onTextChanged: cursorPosition = length
                }
            }
        }

        RowLayout {
            Layout.fillWidth: true
            Item { Layout.fillWidth: true }
            Button {
                text: dialog.running ? I18n.m("main.cancel", "C") : I18n.m("test.close", "C")
                enabled: !dialog.cancelRequested
                onClicked: {
                    if (dialog.running) {
                        dialog.cancelRequested = true;
                        App.cancel_current_job();
                    } else {
                        dialog.close();
                    }
                }
            }
        }
    }
}
