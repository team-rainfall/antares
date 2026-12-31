import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import QtQuick.Dialogs
import io.github.rainfallworks.Antares
import "I18n.js" as I18n

Dialog {
    id: wizard
    property int page: 0
    property var sourceFiles: []
    property string errorText: ""
    property var pendingOverwriteAction: null
    signal createRequested(var request)

    readonly property var formats: [
        { extension: "zip", encryption: true, compression: true },
        { extension: "7z", encryption: true, compression: true },
        { extension: "rar", encryption: true, compression: true },
        { extension: "arc", encryption: true, compression: true },
        { extension: "xp3", encryption: false, compression: true },
        { extension: "tar", encryption: false, compression: false },
        { extension: "tar.gz", encryption: false, compression: true },
        { extension: "tar.bz2", encryption: false, compression: true },
        { extension: "tar.xz", encryption: false, compression: true },
        { extension: "tar.zst", encryption: false, compression: true }
    ]

    modal: true
    title: I18n.t("main.new_archive")
    standardButtons: Dialog.NoButton
    anchors.centerIn: Overlay.overlay
    width: Math.min(620, Overlay.overlay ? Overlay.overlay.width - 40 : 600)
    height: Math.min(520, Overlay.overlay ? Overlay.overlay.height - 40 : 500)
    closePolicy: Popup.CloseOnEscape

    function openWizard(initialPaths) {
        page = 0;
        sourceFiles = [];
        errorText = "";
        pathField.text = "";
        formatBox.currentIndex = 0;
        levelBox.currentIndex = 3;
        encryptBox.checked = false;
        hideNamesBox.checked = false;
        passwordField.text = "";
        confirmField.text = "";
        filesList.currentIndex = -1;
        if (initialPaths && initialPaths.length > 0) addPaths(initialPaths);
        updateOptions();
        open();
    }
    function currentFormat() {
        return formats[Math.max(0, Math.min(formats.length - 1, formatBox.currentIndex))];
    }
    function outputPath() {
        var value = pathField.text.trim();
        if (!value) return "";
        var suffix = "." + currentFormat().extension;
        if (!value.toLowerCase().endsWith(suffix.toLowerCase())) value += suffix;
        return App.absolute_path(value);
    }
    function updateOptions() {
        var choice = currentFormat();
        levelBox.enabled = choice.compression;
        encryptBox.enabled = choice.encryption;
        var enabled = choice.encryption && encryptBox.checked;
        passwordField.enabled = enabled;
        confirmField.enabled = enabled;
        hideNamesBox.enabled = enabled && (choice.extension === "7z" || choice.extension === "rar");
    }
    function validateFirstPage() {
        var text = pathField.text.trim();
        if (!text) {
            errorText = I18n.t("wizard.choose_a_save_location");
            return false;
        }
        var validation = App.validate_save_path(text);
        if (validation) {
            errorText = I18n.t(validation);
            return false;
        }
        if (App.validate_save_path(outputPath())) {
            errorText = I18n.t("wizard.enter_a_valid_save_path");
            return false;
        }
        errorText = "";
        return true;
    }
    function validateSecondPage() {
        var choice = currentFormat();
        if (choice.encryption && encryptBox.checked) {
            if (sourceFiles.length === 0) {
                errorText = I18n.t("wizard.add_at_least_one_file_to_create_an_encrypted_arc");
                return false;
            }
            if (!passwordField.text || passwordField.text !== confirmField.text) {
                errorText = I18n.t("wizard.enter_a_password_and_make_sure_both_entries_matc");
                return false;
            }
        }
        errorText = "";
        return true;
    }
    function finishWizard() {
        if (!validateSecondPage()) return;
        var destination = outputPath();
        var submit = function() {
            var choice = currentFormat();
            var request = {
                operation: "create",
                archive: destination,
                format: choice.extension,
                paths: sourceFiles.slice()
            };
            if (choice.compression) request.compressionLevel = levelBox.currentValue;
            if (choice.encryption && encryptBox.checked) {
                request.password = passwordField.text;
                request.encryptHeaders = hideNamesBox.enabled && hideNamesBox.checked;
            }
            wizard.close();
            wizard.createRequested(request);
        };
        if (App.file_exists(destination)) {
            pendingOverwriteAction = submit;
            overwriteDialog.openMessage(
                I18n.t("wizard.replace_existing_file"),
                I18n.fmt("wizard.arg1_already_exists_replace_it", [App.file_name(destination)]),
                I18n.t("main.replace"), I18n.t("main.cancel"), false, true);
        } else {
            submit();
        }
    }
    function urlToPath(url) {
        var text = String(url);
        if (text.indexOf("file://") === 0) {
            var path = text.slice(7);
            if (path.indexOf("localhost/") === 0) path = path.slice(9);
            if (/^[A-Za-z]:[\\/]/.test(path)) {
                // Already a Windows drive path (file://C:/...).
            } else if (path.charAt(0) !== "/") {
                path = "//" + path;
            } else if (/^\/[A-Za-z]:/.test(path)) {
                path = path.slice(1);
            }
            try { path = decodeURIComponent(path); } catch (error) {}
            return path;
        }
        return text;
    }
    function addPaths(paths) {
        var next = sourceFiles.slice();
        for (var i = 0; i < paths.length; ++i) {
            var path = String(paths[i]);
            if (path && next.indexOf(path) < 0) next.push(path);
        }
        sourceFiles = next;
        errorText = "";
    }

    onClosed: {
        fileDialog.close();
        folderDialog.close();
    }

    ConfirmDialog {
        id: overwriteDialog
        onConfirmed: {
            var action = wizard.pendingOverwriteAction;
            wizard.pendingOverwriteAction = null;
            if (action) action();
        }
        onCancelled: wizard.pendingOverwriteAction = null
    }

    FileDialog {
        id: saveDialog
        fileMode: FileDialog.SaveFile
        title: I18n.t("wizard.save_archive")
        nameFilters: [I18n.fmt("wizard.arg1_archive_arg2", [wizard.currentFormat().extension.toUpperCase(), wizard.currentFormat().extension])]
        defaultSuffix: wizard.currentFormat().extension
        onAccepted: {
            var chosen = selectedFile;
            if (!chosen && selectedFiles && selectedFiles.length > 0) chosen = selectedFiles[0];
            if (!chosen) chosen = currentFile;
            var targetPath = wizard.urlToPath(chosen);
            pathField.text = targetPath;
            pathField.cursorPosition = targetPath.length;
            pathField.forceActiveFocus();
            wizard.errorText = "";
        }
    }
    FileDialog {
        id: fileDialog
        fileMode: FileDialog.OpenFiles
        title: I18n.t("wizard.add_files_ellipsis")
        onAccepted: wizard.addPaths(selectedFiles.map(wizard.urlToPath))
    }
    FolderDialog {
        id: folderDialog
        title: I18n.t("wizard.add_folder_ellipsis")
        onAccepted: wizard.addPaths([wizard.urlToPath(selectedFolder)])
    }

    contentItem: ColumnLayout {
        spacing: 12

        Label {
            text: wizard.page === 0 ? I18n.t("wizard.format_and_save_location") : I18n.t("wizard.contents_and_encryption")
            font.bold: true
            font.pointSize: 11
        }

        StackLayout {
            Layout.fillWidth: true
            Layout.fillHeight: true
            currentIndex: wizard.page

            ColumnLayout {
                spacing: 12
                GridLayout {
                    columns: 2
                    columnSpacing: 12
                    rowSpacing: 10
                    Layout.fillWidth: true

                    Label { text: I18n.t("wizard.archive_format") }
                    ComboBox {
                        id: formatBox
                        Layout.fillWidth: true
                        model: wizard.formats.map(function(item) { return item.extension.toUpperCase(); })
                        onCurrentIndexChanged: wizard.updateOptions()
                    }

                    Label { text: I18n.t("wizard.compression_level") }
                    ComboBox {
                        id: levelBox
                        Layout.fillWidth: true
                        textRole: "text"
                        valueRole: "value"
                        model: [
                            { text: I18n.t("wizard.store_no_compression"), value: 0 },
                            { text: I18n.t("wizard.fastest"), value: 1 },
                            { text: I18n.t("wizard.fast"), value: 3 },
                            { text: I18n.t("wizard.normal"), value: 5 },
                            { text: I18n.t("wizard.good"), value: 7 },
                            { text: I18n.t("wizard.best"), value: 9 }
                        ]
                    }

                    Label { text: I18n.t("wizard.save_location") }
                    RowLayout {
                        Layout.fillWidth: true
                        spacing: 6
                        TextField {
                            id: pathField
                            Layout.fillWidth: true
                            onTextChanged: wizard.errorText = ""
                        }
                        Button {
                            text: I18n.t("wizard.browse_ellipsis")
                            onClicked: {
                                var current = pathField.text.trim();
                                if (current.length > 0) saveDialog.currentFile = App.file_url(App.absolute_path(current));
                                saveDialog.open();
                            }
                        }
                    }
                }
                Item { Layout.fillHeight: true }
            }

            ColumnLayout {
                spacing: 10
                ListView {
                    id: filesList
                    Layout.fillWidth: true
                    Layout.fillHeight: true
                    clip: true
                    model: wizard.sourceFiles
                    ScrollBar.vertical: ScrollBar { policy: ScrollBar.AsNeeded }
                    delegate: ItemDelegate {
                        required property string modelData
                        required property int index
                        width: filesList.width
                        text: modelData
                        highlighted: filesList.currentIndex === index
                        onClicked: filesList.currentIndex = index
                        ToolTip.visible: hovered
                        ToolTip.text: modelData
                    }
                    Label {
                        anchors.centerIn: parent
                        visible: wizard.sourceFiles.length === 0
                        text: I18n.t("wizard.initial_files")
                        color: palette.placeholderText
                    }
                }
                RowLayout {
                    Layout.fillWidth: true
                    spacing: 6
                    Button { text: I18n.t("wizard.add_files_ellipsis"); onClicked: fileDialog.open() }
                    Button { text: I18n.t("wizard.add_folder_ellipsis"); onClicked: folderDialog.open() }
                    Button {
                        text: I18n.t("wizard.remove")
                        enabled: filesList.currentIndex >= 0 && filesList.currentIndex < wizard.sourceFiles.length
                        onClicked: {
                            var next = wizard.sourceFiles.slice();
                            next.splice(filesList.currentIndex, 1);
                            wizard.sourceFiles = next;
                            filesList.currentIndex = -1;
                        }
                    }
                    Item { Layout.fillWidth: true }
                }
                CheckBox {
                    id: encryptBox
                    text: I18n.t("wizard.encrypt_with_a_password")
                    onCheckedChanged: wizard.updateOptions()
                }
                GridLayout {
                    columns: 2
                    columnSpacing: 12
                    rowSpacing: 8
                    Layout.fillWidth: true
                    Label { text: I18n.t("wizard.password") }
                    TextField {
                        id: passwordField
                        Layout.fillWidth: true
                        echoMode: TextInput.Password
                        enabled: false
                        onTextChanged: wizard.errorText = ""
                    }
                    Label { text: I18n.t("wizard.confirm_password") }
                    TextField {
                        id: confirmField
                        Layout.fillWidth: true
                        echoMode: TextInput.Password
                        enabled: false
                        onTextChanged: wizard.errorText = ""
                    }
                }
                CheckBox {
                    id: hideNamesBox
                    text: I18n.t("wizard.also_hide_file_names")
                    enabled: false
                }
            }
        }

        Label {
            Layout.fillWidth: true
            visible: wizard.errorText.length > 0
            text: wizard.errorText
            color: "#c43c35"
            wrapMode: Text.Wrap
        }

        RowLayout {
            Layout.fillWidth: true
            Item { Layout.fillWidth: true }
            Button {
                text: I18n.t("main.cancel")
                onClicked: wizard.close()
            }
            Button {
                visible: wizard.page === 1
                text: I18n.t("wizard.back")
                onClicked: { wizard.errorText = ""; wizard.page = 0; }
            }
            Button {
                visible: wizard.page === 0
                text: I18n.t("wizard.next")
                highlighted: true
                onClicked: {
                    if (wizard.validateFirstPage()) wizard.page = 1;
                }
            }
            Button {
                visible: wizard.page === 1
                text: I18n.t("wizard.create")
                highlighted: true
                onClicked: wizard.finishWizard()
            }
        }
    }
}
