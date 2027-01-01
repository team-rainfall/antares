import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import "I18n.js" as I18n

Dialog {
    id: dialog
    property bool multiple: false
    property string currentName: ""
    property string prompt: ""
    signal renameEntered(string name)

    modal: true
    title: I18n.t("main.rename")
    standardButtons: Dialog.NoButton
    anchors.centerIn: Overlay.overlay
    width: Math.min(440, Overlay.overlay ? Overlay.overlay.width - 40 : 400)

    function ask(isMultiple, name) {
        multiple = isMultiple;
        currentName = name || "";
        prompt = multiple ? I18n.t("main.enter_a_prefix_items_will_be_numbered_and_keep_t") : I18n.t("main.new_name");
        nameField.text = multiple ? "" : currentName;
        open();
        nameField.forceActiveFocus();
        nameField.selectAll();
    }

    contentItem: ColumnLayout {
        spacing: 12
        Label { Layout.fillWidth: true; text: dialog.prompt; wrapMode: Text.Wrap }
        TextField {
            id: nameField
            Layout.fillWidth: true
            onAccepted: acceptButton.clicked()
        }
        RowLayout {
            Layout.fillWidth: true
            Item { Layout.fillWidth: true }
            Button { text: I18n.m("main.cancel", "C"); onClicked: dialog.close() }
            Button {
                id: acceptButton
                text: I18n.m("main.ok", "O")
                highlighted: true
                enabled: nameField.text.length > 0
                onClicked: {
                    var value = nameField.text;
                    dialog.close();
                    dialog.renameEntered(value);
                }
            }
        }
    }
}
