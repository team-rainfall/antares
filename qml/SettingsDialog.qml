import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import "I18n.js" as I18n

Dialog {
    id: dialog
    property string language: ""
    property bool showInformationPanel: true
    property alias useImageViewer: viewerBox.checked
    property bool allowCrcErrors: false
    property bool trailingSlashDirectories: true
    property bool previewLimitEnabled: true
    property int previewLimitMb: 32
    property bool previewVideos: true
    property string viewMode: "normal"
    property bool showProgressDetails: true
    property bool foldersFirst: true
    property bool mergeDirectoryChains: false
    property real tableScale: 1.0
    property var backendOrder: []
    property var disabledBackends: []
    property var savedPasswords: []
    signal clearSavedPasswords()
    signal acceptedSettings(string language, bool showInfo, bool allowCrc, bool trailingSlash, real scale, var order, var disabled, bool previewLimit, int previewLimitMb, bool previewVideos, string viewMode, bool showProgressDetails, bool foldersFirst, bool mergeChains)

    modal: true
    title: I18n.t("main.settings")
    standardButtons: Dialog.NoButton
    anchors.centerIn: Overlay.overlay
    width: Math.min(700, Overlay.overlay ? Overlay.overlay.width - 40 : 660)

    function openSettings(languageCode, showInfo, allowCrc, trailingSlash, scaleValue, order, disabled, previewLimit, previewLimitMb, previewVideos, viewModeValue, progressDetailsValue, foldersFirstValue, mergeChainsValue) {
        languageBox.currentIndex = 0;
        for (var i = 0; i < languageBox.model.length; ++i) {
            if (languageBox.model[i].value === languageCode) { languageBox.currentIndex = i; break; }
        }
        viewBox.currentIndex = viewModeValue === "tree" ? 1 : 0;
        progressDetailsBox.checked = progressDetailsValue !== false;
        foldersFirstBox.checked = foldersFirstValue !== false;
        mergeChainsBox.checked = mergeChainsValue === true;
        showInfoBox.checked = showInfo;
        crcBox.checked = allowCrc;
        slashBox.checked = trailingSlash;
        scaleSlider.value = scaleValue > 0 ? scaleValue : 1.0;
        backendOrder = Array.isArray(order) ? order.slice() : ["rust-zip", "rust-tar", "sevenz-turbo", "rar-rs", "pigzpp", "arcmax", "xp3", "appimage", "antares", "isomage", "libarchive", "sevenzip"];
        disabledBackends = Array.isArray(disabled) ? disabled.slice() : [];
        previewLimitBox.checked = previewLimit;
        previewLimitSpin.value = Math.max(1, Math.min(1024, Math.round(Number(previewLimitMb) || 32)));
        previewVideoBox.checked = previewVideos;
        showSavedPasswordsBox.checked = false;
        open();
    }
    readonly property var backendNames: ({
        "rust-zip": "zip-rs", "rust-tar": "flate2", "sevenz-turbo": "sevenz-turbo",
        "rar-rs": "rar-rs", "pigzpp": "pigzpp", "arcmax": "arcmax", "xp3": "xp3-tool", "appimage": "AppImage", "antares": "Antares", "isomage": "isomage", "libarchive": "libarchive", "sevenzip": "7-Zip"
    })
    function backendDescription(id) {
        return I18n.t("backend." + id.replace(/-/g, "_") + "_description");
    }
    function setBackendEnabled(id, enabled) {
        var next = disabledBackends.slice();
        var index = next.indexOf(id);
        if (enabled && index >= 0) next.splice(index, 1);
        else if (!enabled && index < 0) next.push(id);
        disabledBackends = next;
    }
    function moveBackend(index, delta) {
        var target = index + delta;
        if (index < 0 || target < 0 || target >= backendOrder.length) return;
        var next = backendOrder.slice();
        var value = next[index];
        next[index] = next[target];
        next[target] = value;
        backendOrder = next;
    }

    contentItem: ColumnLayout {
        spacing: 12
        RowLayout {
            Layout.fillWidth: true
            Layout.preferredHeight: 460
            spacing: 12
            SideTabBar {
                Layout.fillHeight: true
                Layout.preferredWidth: 132
                model: [I18n.t("main.general"), I18n.t("main.behavior"), I18n.t("password.tab")]
                currentIndex: settingsTabs.currentIndex
                onActivated: function(index) { settingsTabs.currentIndex = index; }
            }
            StackLayout {
                id: settingsTabs
                Layout.fillWidth: true
                Layout.fillHeight: true
                currentIndex: 0

            ColumnLayout {
                spacing: 12
                GridLayout {
                    columns: 2
                    columnSpacing: 14
                    rowSpacing: 12
                    Layout.fillWidth: true
                    Label { text: I18n.t("main.interface_language") }
                    ComboBox {
                        id: languageBox
                        Layout.fillWidth: true
                        model: [
                            { text: I18n.t("main.follow_system"), value: "" },
                            { text: "简体中文", value: "zh_CN" },
                            { text: "繁體中文", value: "zh_TW" },
                            { text: "English", value: "en" }
                        ]
                        textRole: "text"
                        valueRole: "value"
                    }
                    Label { text: I18n.t("main.view") }
                    ComboBox {
                        id: viewBox
                        Layout.fillWidth: true
                        textRole: "text"
                        valueRole: "value"
                        model: [
                            { text: I18n.t("main.view_normal"), value: "normal" },
                            { text: I18n.t("main.view_tree"), value: "tree" }
                        ]
                    }
                    Label { text: I18n.t("main.file_list_scale") }
                    RowLayout {
                        Layout.fillWidth: true
                        spacing: 10
                        Slider {
                            id: scaleSlider
                            Layout.fillWidth: true
                            from: 0.75
                            to: 2.0
                            stepSize: 0.05
                            snapMode: Slider.SnapAlways
                            value: 1.0
                        }
                        Label {
                            Layout.preferredWidth: 48
                            horizontalAlignment: Text.AlignRight
                            text: Math.round(scaleSlider.value * 100) + "%"
                        }
                    }
                }
                Label {
                    Layout.fillWidth: true
                    text: I18n.t("main.hold_ctrl_and_scroll_the_mouse_wheel_over_the_fi")
                    wrapMode: Text.Wrap
                    color: palette.placeholderText
                }
                CheckBox {
                    id: showInfoBox
                    text: I18n.t("main.show_information_panel_on_right")
                }
                CheckBox {
                    id: viewerBox
                    text: I18n.t("main.use_builtin_image_viewer")
                }
                CheckBox {
                    id: foldersFirstBox
                    text: I18n.t("main.folders_first")
                }
                CheckBox {
                    id: mergeChainsBox
                    text: I18n.t("main.merge_directory_chains")
                }
                CheckBox {
                    id: progressDetailsBox
                    text: I18n.t("main.show_progress_details")
                }
                Item { Layout.fillHeight: true }
            }

            ColumnLayout {
                spacing: 10
                CheckBox {
                    id: crcBox
                    text: I18n.t("main.allow_accessing_files_with_damaged_crc32")
                }
                CheckBox {
                    id: slashBox
                    text: I18n.t("main.treat_file_names_ending_in_as_folders")
                }
                RowLayout {
                    Layout.fillWidth: true
                    spacing: 8
                    CheckBox {
                        id: previewLimitBox
                        text: I18n.t("main.only_preview_files_smaller_than")
                    }
                    SpinBox {
                        id: previewLimitSpin
                        from: 1
                        to: 1024
                        value: 32
                        editable: true
                        enabled: previewLimitBox.checked
                        Layout.preferredWidth: 110
                    }
                    Label {
                        text: "MB"
                        enabled: previewLimitBox.checked
                    }
                    Item { Layout.fillWidth: true }
                }
                CheckBox {
                    id: previewVideoBox
                    text: I18n.t("main.preview_videos")
                }
                Label {
                    text: I18n.t("backend.priority_title")
                    font.bold: true
                }
                Label {
                    Layout.fillWidth: true
                    text: I18n.t("backend.priority_hint")
                    wrapMode: Text.Wrap
                    color: palette.placeholderText
                }
                Rectangle {
                    Layout.fillWidth: true
                    Layout.fillHeight: true
                    color: palette.base
                    border.color: palette.mid
                    border.width: 1
                    radius: 3
                    ScrollView {
                        id: backendScroll
                        anchors.fill: parent
                        anchors.margins: 6
                        clip: true
                        contentWidth: availableWidth
                        ColumnLayout {
                            width: backendScroll.availableWidth
                            spacing: 2
                            Repeater {
                                model: dialog.backendOrder
                                delegate: RowLayout {
                                    required property string modelData
                                    required property int index
                                    Layout.fillWidth: true
                                    spacing: 6
                                    CheckBox {
                                        text: dialog.backendNames[modelData]
                                        checked: dialog.disabledBackends.indexOf(modelData) < 0
                                        Layout.fillWidth: true
                                        onToggled: dialog.setBackendEnabled(modelData, checked)
                                    }
                                    ToolButton {
                                        id: infoButton
                                        icon.name: I18n.themeIcon("dialog-information")
                                        icon.source: "qrc:/icons/info.svg"
                                        icon.width: 18
                                        icon.height: 18
                                        icon.color: palette.buttonText
                                        hoverEnabled: true
                                        Accessible.name: dialog.backendNames[modelData]
                                        Accessible.description: dialog.backendDescription(modelData)
                                        onClicked: descriptionTip.open()
                                        ToolTip {
                                            id: descriptionTip
                                            text: dialog.backendDescription(modelData)
                                            width: Math.min(320, dialog.width - 32)
                                            visible: infoButton.hovered || infoButton.visualFocus
                                            timeout: -1
                                        }
                                    }
                                    ToolButton {
                                        text: "▲"
                                        enabled: index > 0
                                        ToolTip.visible: hovered
                                        ToolTip.text: I18n.t("backend.move_up")
                                        onClicked: dialog.moveBackend(index, -1)
                                    }
                                    ToolButton {
                                        text: "▼"
                                        enabled: index < dialog.backendOrder.length - 1
                                        ToolTip.visible: hovered
                                        ToolTip.text: I18n.t("backend.move_down")
                                        onClicked: dialog.moveBackend(index, 1)
                                    }
                                }
                            }
                        }
                    }
                }
            }

            ColumnLayout {
                spacing: 12
                RowLayout {
                    Layout.fillWidth: true
                    CheckBox {
                        id: showSavedPasswordsBox
                        text: I18n.t("password.show_passwords")
                    }
                    Item { Layout.fillWidth: true }
                    Button {
                        text: I18n.t("password.clear_all")
                        enabled: dialog.savedPasswords.length > 0
                        onClicked: dialog.clearSavedPasswords()
                    }
                }
                Label {
                    Layout.fillWidth: true
                    Layout.fillHeight: true
                    visible: dialog.savedPasswords.length === 0
                    text: I18n.t("password.none_saved")
                    color: palette.placeholderText
                    horizontalAlignment: Text.AlignHCenter
                    verticalAlignment: Text.AlignVCenter
                }
                ScrollView {
                    id: passwordsScroll
                    Layout.fillWidth: true
                    Layout.fillHeight: true
                    visible: dialog.savedPasswords.length > 0
                    clip: true
                    contentWidth: availableWidth
                    ColumnLayout {
                        width: passwordsScroll.availableWidth
                        spacing: 12
                        Repeater {
                            model: dialog.savedPasswords
                            delegate: ColumnLayout {
                                required property var modelData
                                Layout.fillWidth: true
                                spacing: 4
                                Label {
                                    Layout.fillWidth: true
                                    text: modelData.archive
                                    textFormat: Text.PlainText
                                    wrapMode: Text.WrapAnywhere
                                }
                                TextField {
                                    Layout.fillWidth: true
                                    text: modelData.password
                                    readOnly: true
                                    selectByMouse: true
                                    echoMode: showSavedPasswordsBox.checked ? TextInput.Normal : TextInput.Password
                                    Accessible.name: I18n.t("wizard.password")
                                }
                            }
                        }
                    }
                }
            }
            }
        }
        RowLayout {
            Layout.fillWidth: true
            Item { Layout.fillWidth: true }
            Button { text: I18n.m("main.cancel", "C"); onClicked: dialog.close() }
            Button {
                text: I18n.m("main.ok", "O")
                highlighted: true
                onClicked: {
                    var code = languageBox.currentIndex >= 0 ? languageBox.model[languageBox.currentIndex].value : "";
                    var mode = viewBox.currentIndex >= 0 ? viewBox.model[viewBox.currentIndex].value : "normal";
                    dialog.close();
                    dialog.acceptedSettings(code, showInfoBox.checked, crcBox.checked, slashBox.checked, scaleSlider.value, backendOrder, disabledBackends,
                        previewLimitBox.checked, previewLimitSpin.value, previewVideoBox.checked, mode,
                        progressDetailsBox.checked, foldersFirstBox.checked, mergeChainsBox.checked);
                }
            }
        }
    }
}
