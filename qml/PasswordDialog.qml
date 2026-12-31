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
            text: I18n.t("password.show_password")
        }
        CheckBox {
            id: savePasswordBox
            text: I18n.t("password.save_for_archive")
        }
        RowLayout {
            Layout.fillWidth: true
            Item { Layout.fillWidth: true }
            Button {
                text: I18n.t("main.cancel")
                onClicked: dialog.close()
            }
            Button {
                id: acceptButton
                text: I18n.t("main.ok")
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
