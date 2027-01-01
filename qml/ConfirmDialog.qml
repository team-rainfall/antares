import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import "I18n.js" as I18n

Dialog {
    id: dialog
    property string message: ""
    property string acceptText: ""
    property string rejectText: ""
    property bool destructive: false
    property bool showReject: true
    signal confirmed()
    signal cancelled()

    modal: true
    title: ""
    standardButtons: Dialog.NoButton
    anchors.centerIn: Overlay.overlay
    width: Math.min(460, Overlay.overlay ? Overlay.overlay.width - 40 : 420)

    function openMessage(titleText, text, acceptLabel, rejectLabel, isDestructive, canReject) {
        title = titleText;
        message = text;
        acceptText = acceptLabel || I18n.m("main.ok", "O");
        rejectText = rejectLabel || I18n.m("main.cancel", "C");
        destructive = !!isDestructive;
        showReject = canReject !== false;
        open();
    }

    contentItem: ColumnLayout {
        spacing: 14
        Label {
            Layout.fillWidth: true
            text: dialog.message
            wrapMode: Text.Wrap
            textFormat: Text.PlainText
        }
        RowLayout {
            Layout.fillWidth: true
            Item { Layout.fillWidth: true }
            Button {
                text: dialog.rejectText
                visible: dialog.showReject
                onClicked: { dialog.close(); dialog.cancelled(); }
            }
            Button {
                text: dialog.acceptText
                highlighted: true
                onClicked: { dialog.close(); dialog.confirmed(); }
            }
        }
    }
}
