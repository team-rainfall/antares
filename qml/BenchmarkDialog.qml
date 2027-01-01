import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import "I18n.js" as I18n

Dialog {
    id: dialog
    title: I18n.t("bench.title")
    modal: true
    anchors.centerIn: Overlay.overlay
    width: Math.min(900, Overlay.overlay.width - 24)
    height: Math.min(590, Overlay.overlay.height - 24)
    standardButtons: Dialog.Close
    property var rows: []
    required property var backends
    required property var names
    signal requested(var request)
    readonly property var formats: ({
        "all": ["zip", "tar.gz", "7z", "arc", "xp3"], "rust-zip": ["zip"],
        "rust-tar": ["tar.gz"], "pigzpp": ["zip", "tar.gz"], "sevenz-turbo": ["7z"],
        "arcmax": ["arc"], "xp3": ["xp3"],
        "libarchive": ["zip", "tar.gz", "7z"],
        "sevenzip": ["zip", "7z"]
    })
    readonly property string backendId: backend.currentIndex > 0 ? backends[backend.currentIndex - 1] : "all"
    readonly property var choices: formats[backendId] || []
    function timing(ms) {
        return ms === undefined ? "—" : ms.toFixed(2) + " / " + (size.value * 1000 / ms).toFixed(1);
    }
    function start() {
        rows = [];
        requested({operation: "benchmark", backend: backendId, sizeMiB: size.value,
                   format: format.currentIndex > 0 ? choices[format.currentIndex - 1] : "all",
                   profile: ["mixed", "text", "random"][profile.currentIndex]});
    }

    contentItem: ColumnLayout {
        spacing: 10
        GridLayout {
            Layout.fillWidth: true
            columns: 4
            Label { text: I18n.t("bench.backend") }
            ComboBox {
                id: backend
                Layout.fillWidth: true
                model: [I18n.t("bench.all")].concat(dialog.backends.map(function(id) { return dialog.names[id]; }))
                onActivated: { format.currentIndex = 0; dialog.rows = []; }
            }
            Label { text: I18n.t("bench.format") }
            ComboBox {
                id: format
                Layout.fillWidth: true
                model: [I18n.t("bench.all")].concat(dialog.choices)
                onActivated: dialog.rows = []
            }
            Label { text: I18n.t("bench.size") }
            SpinBox {
                id: size
                from: 1; to: 256; value: 16
                editable: true
                Layout.fillWidth: true
                onValueChanged: dialog.rows = []
            }
            Label { text: I18n.t("bench.profile") }
            ComboBox {
                id: profile
                Layout.fillWidth: true
                model: [I18n.t("bench.mixed"), I18n.t("bench.text"), I18n.t("bench.random")]
                onActivated: dialog.rows = []
            }
        }
        RowLayout {
            Label {
                Layout.fillWidth: true
                wrapMode: Text.Wrap
                text: I18n.t("bench.note")
            }
            Button {
                text: I18n.m("bench.run", "R")
                highlighted: true
                onClicked: dialog.start()
            }
        }
        ScrollView {
            id: scroll
            Layout.fillWidth: true
            Layout.fillHeight: true
            contentWidth: Math.max(760, availableWidth)
            contentHeight: results.height
            clip: true
            Column {
                id: results
                width: scroll.contentWidth
                Repeater {
                    model: [null].concat(dialog.rows)
                    delegate: Column {
                        required property var modelData
                        required property int index
                        width: results.width
                        readonly property var row: modelData || ({})
                        readonly property var cells: index === 0 ? [I18n.t("bench.backend"), I18n.t("bench.format"),
                            I18n.t("bench.encode"), I18n.t("bench.packed"), I18n.t("bench.list"), I18n.t("bench.decode")] :
                            [row.backend, row.format, dialog.timing(row.encodeMs), row.packedBytes === undefined ? "—" :
                             (row.packedBytes / 1048576).toFixed(3), row.listMs === undefined ? "—" : row.listMs.toFixed(2), dialog.timing(row.decodeMs)]
                        Row {
                            width: parent.width
                            Repeater {
                                model: parent.parent.cells
                                Label {
                                    required property int index
                                    required property string modelData
                                    width: parent.width * [0.17, 0.1, 0.21, 0.16, 0.14, 0.22][index]
                                    font.bold: parent.parent.index === 0
                                    horizontalAlignment: index < 2 ? Text.AlignLeft : Text.AlignRight
                                    verticalAlignment: Text.AlignVCenter
                                    height: 28
                                    text: modelData
                                }
                            }
                        }
                        Label {
                            visible: !!parent.row.error
                            width: parent.width
                            wrapMode: Text.Wrap
                            textFormat: Text.PlainText
                            text: visible ? I18n.t(parent.row.error) : ""
                        }
                    }
                }
            }
        }
    }
}
