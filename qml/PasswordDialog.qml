import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import "I18n.js" as I18n

Dialog {
    id: dialog
    property string prompt: ""
    signal passwordEntered(string password, bool savePassword)

    modal: true
    title: I18n.t("main.archive_password")
    standardButtons: Dialog.NoButton
    anchors.centerIn: Overlay.overlay
    width: Math.min(420, Overlay.overlay ? Overlay.overlay.width - 40 : 380)
    closePolicy: Popup.CloseOnEscape

    function ask(message, savePassword) {
        prompt = message;
        passwordField.text = "";
        showPasswordBox.checked = false;
        savePasswordBox.checked = savePassword === true;
        open();
        passwordField.forceActiveFocus();
    }

    contentItem: ColumnLayout {
        spacing: 12
        Label {
            Layout.fillWidth: true
            text: dialog.prompt
            wrapMode: Text.Wrap
        }
        TextField {
            id: passwordField
            Layout.fillWidth: true
            echoMode: showPasswordBox.checked ? TextInput.Normal : TextInput.Password
            placeholderText: I18n.t("wizard.password")
            onAccepted: acceptButton.clicked()
        }
        CheckBox {
            id: showPasswordBox
            text: I18n.m("password.show_password", "S")
        }
        CheckBox {
            id: savePasswordBox
            text: I18n.m("password.save_for_archive", "A")
        }
        RowLayout {
            Layout.fillWidth: true
            Item { Layout.fillWidth: true }
            Button {
                text: I18n.m("main.cancel", "C")
                onClicked: dialog.close()
            }
            Button {
                id: acceptButton
                text: I18n.m("main.ok", "O")
                highlighted: true
                enabled: passwordField.text.length > 0
                onClicked: {
                    if (passwordField.text.length === 0) return;
                    var value = passwordField.text;
                    dialog.passwordEntered(value, savePasswordBox.checked);
                    dialog.close();
                }
            }
        }
    }
}
