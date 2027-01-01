import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import "I18n.js" as I18n

Dialog {
    id: dialog
    property var existing: ({})
    property var incoming: ({})
    property bool canRepeat: false
    property var decisionCallback: null

    modal: true
    title: I18n.t("main.name_conflict")
    standardButtons: Dialog.NoButton
    anchors.centerIn: Overlay.overlay
    width: Math.min(680, Overlay.overlay ? Overlay.overlay.width - 40 : 640)

    function openWith(existingItem, incomingItem, canRepeatChoice, callback) {
        existing = existingItem || ({});
        incoming = incomingItem || ({});
        canRepeat = !!canRepeatChoice;
        decisionCallback = callback;
        repeatBox.checked = false;
        open();
    }

    function describe(item, path) {
        var lines = [];
        lines.push(I18n.t("main.name") + "：" + (item.name || ""));
        lines.push(I18n.t("main.path") + "：" + (path || ""));
        lines.push(I18n.t("main.type") + "：" + (item.isDirectory ? I18n.t("main.folder") : I18n.t("main.file")));
        var size = item.isDirectory ? "—" : (typeof item.size === "number" ? item.size : 0);
        lines.push(I18n.t("main.size") + "：" + (item.isDirectory ? size : formatBytes(size)));
        var modified = item.modified ? new Date(item.modified) : null;
        lines.push(I18n.t("main.date_modified") + "：" + (modified && !isNaN(modified.getTime()) ? Qt.formatDateTime(modified, "yyyy-MM-dd HH:mm") : "—"));
        return lines.join("\n");
    }
    function formatBytes(bytes) {
        if (bytes === undefined || bytes === null || bytes < 0) return "—";
        var units = ["B", "KiB", "MiB", "GiB", "TiB"];
        var value = Number(bytes), unit = 0;
        while (value >= 1024 && unit < units.length - 1) { value /= 1024; ++unit; }
        return value.toFixed(unit === 0 || value >= 100 ? 0 : 1) + " " + units[unit];
    }
    function finish(decision) {
        var callback = decisionCallback;
        decisionCallback = null;
        var applyRemaining = repeatBox.checked;
        dialog.close();
        if (callback) callback(decision, applyRemaining);
    }

    contentItem: ColumnLayout {
        spacing: 12
        RowLayout {
            Layout.fillWidth: true
            spacing: 12

            Rectangle {
                Layout.fillWidth: true
                Layout.preferredHeight: 178
                color: palette.window
                border.color: palette.mid
                radius: 3
                ColumnLayout {
                    anchors.fill: parent
                    anchors.margins: 10
                    spacing: 8
                    Label {
                        text: {
                            var source = dialog.existing.source || "";
                            return source !== "" ? I18n.t("main.item_already_chosen_in_this_batch") : I18n.t("main.item_in_archive");
                        }
                        font.bold: true
                    }
                    Label {
                        Layout.fillWidth: true
                        text: dialog.describe(dialog.existing, dialog.existing.source || dialog.existing.fullPath)
                        wrapMode: Text.Wrap
                        textFormat: Text.PlainText
                    }
                    Item { Layout.fillHeight: true }
                }
            }

            Rectangle {
                Layout.fillWidth: true
                Layout.preferredHeight: 178
                color: palette.window
                border.color: palette.mid
                radius: 3
                ColumnLayout {
                    anchors.fill: parent
                    anchors.margins: 10
                    spacing: 8
                    Label { text: I18n.t("main.incoming_item"); font.bold: true }
                    Label {
                        Layout.fillWidth: true
                        text: dialog.describe(dialog.incoming, dialog.incoming.source || dialog.incoming.fullPath)
                        wrapMode: Text.Wrap
                        textFormat: Text.PlainText
                    }
                    Item { Layout.fillHeight: true }
                }
            }
        }
        CheckBox {
            id: repeatBox
            visible: dialog.canRepeat
            text: I18n.m("main.apply_to_remaining_conflicts", "A")
        }
        RowLayout {
            Layout.fillWidth: true
            Item { Layout.fillWidth: true }
            Button { text: I18n.m("main.cancel", "C"); onClicked: dialog.finish("") }
            Button { text: I18n.m("main.skip", "S"); onClicked: dialog.finish("skip") }
            Button { text: I18n.m("main.replace", "R"); highlighted: true; onClicked: dialog.finish("replace") }
        }
    }
}
