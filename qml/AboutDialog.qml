import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import io.github.rainfallworks.Antares
import "I18n.js" as I18n

Dialog {
    id: dialog
    property var meta: ({})
    property var licenseEntries: []
    property int selectedLicense: 0
    readonly property string versionText: {
        if (!meta.version) return "";
        return meta.codename ? (meta.version + ' "' + meta.codename + '"') : meta.version;
    }

    modal: true
    title: I18n.t("main.about_rainfall_antares")
    standardButtons: Dialog.NoButton
    anchors.centerIn: Overlay.overlay
    width: Math.min(820, Overlay.overlay ? Overlay.overlay.width - 40 : 780)
    height: Math.min(660, Overlay.overlay ? Overlay.overlay.height - 40 : 620)
    closePolicy: Popup.CloseOnEscape

    function loadMetadata() {
        try {
            meta = JSON.parse(App.app_metadata() || "{}");
        } catch (error) {
            meta = ({});
        }
        if (licenseEntries.length === 0) loadLicenseEntries();
    }

    function loadLicenseEntries() {
        var data = {};
        try { data = JSON.parse(App.licenses() || "{}"); } catch (error) { data = ({}); }
        var texts = data.texts || {};
        var result = [];
        function bodyFor(entry) {
            var lines = [];
            var title = entry.name || "";
            if (entry.version) title += " " + entry.version;
            if (entry.codename) title += ' "' + entry.codename + '"';
            lines.push(title);
            if (entry.description) lines.push(entry.description);
            if (entry.license) lines.push("License: " + entry.license);
            if (entry.copyright) lines.push(entry.copyright);
            if (entry.creators) lines.push(entry.creators);
            if (entry.homepage) lines.push(entry.homepage);
            if (entry.notice) lines.push(entry.notice);
            var ids = entry.licenseTextIds || [];
            for (var i = 0; i < ids.length; ++i) {
                var item = texts[ids[i]];
                if (!item) continue;
                lines.push("");
                lines.push("--- " + (item.name || "") + " ---");
                lines.push(item.text || "");
            }
            return lines.join("\n");
        }
        function push(entry, title) {
            result.push({ title: title, body: bodyFor(entry) });
        }
        if (data.application) {
            var app = data.application;
            var appTitle = (app.name || "Rainfall Antares")
                + (app.version ? " " + app.version : "")
                + (app.codename ? ' "' + app.codename + '"' : "");
            push(app, appTitle);
        }
        var components = Array.isArray(data.components) ? data.components.slice() : [];
        var categoryOrder = { "Bundled": 0, "System": 1, "Rust crate": 2 };
        components.sort(function(a, b) {
            var ac = categoryOrder[a.category] !== undefined ? categoryOrder[a.category] : 9;
            var bc = categoryOrder[b.category] !== undefined ? categoryOrder[b.category] : 9;
            if (ac !== bc) return ac - bc;
            var an = String(a.name || "").toLowerCase();
            var bn = String(b.name || "").toLowerCase();
            if (an !== bn) return an < bn ? -1 : 1;
            return String(a.version || "").localeCompare(String(b.version || ""));
        });
        for (var j = 0; j < components.length; ++j) {
            var component = components[j];
            var title = (component.name || "") + (component.version ? " " + component.version : "");
            push(component, title);
        }
        licenseEntries = result;
        selectedLicense = 0;
    }

    onAboutToShow: loadMetadata()

    contentItem: ColumnLayout {
        spacing: 12
        RowLayout {
            Layout.fillWidth: true
            Layout.fillHeight: true
            Layout.preferredHeight: 480
            spacing: 12

            SideTabBar {
                Layout.fillHeight: true
                Layout.preferredWidth: 132
                model: [I18n.t("main.about"), I18n.t("main.licenses")]
                currentIndex: aboutTabs.currentIndex
                onActivated: function(index) { aboutTabs.currentIndex = index; }
            }

            StackLayout {
                id: aboutTabs
                Layout.fillWidth: true
                Layout.fillHeight: true
                currentIndex: 0

                ColumnLayout {
                    spacing: 12

                    Rectangle {
                        Layout.fillWidth: true
                        Layout.preferredHeight: Math.round(width * 360 / 1260)
                        clip: true
                        radius: 4
                        color: palette.mid

                        Image {
                            anchors.fill: parent
                            source: "qrc:/icons/about-banner.png"
                            sourceSize.width: 1260
                            sourceSize.height: 360
                            fillMode: Image.PreserveAspectCrop
                            asynchronous: false
                        }
                    }

                    Label {
                        Layout.fillWidth: true
                        text: "Rainfall Antares"
                        font.pointSize: 14
                        font.bold: true
                    }
                    Label {
                        Layout.fillWidth: true
                        text: I18n.fmt("about.version_arg1", [dialog.versionText])
                        font.bold: true
                    }
                    Label {
                        Layout.fillWidth: true
                        text: dialog.meta.description || ""
                        wrapMode: Text.Wrap
                        visible: text.length > 0
                    }
                    Label {
                        Layout.fillWidth: true
                        text: "(c)2026 Team Rainfall,Licensed under GPLv3 License."
                        wrapMode: Text.Wrap
                        textFormat: Text.PlainText
                    }
                    Label {
                        Layout.fillWidth: true
                        text: "Created by Hiyama Rika,Muhuai|An"
                        wrapMode: Text.Wrap
                        textFormat: Text.PlainText
                    }
                    Item { Layout.fillHeight: true }
                }

                RowLayout {
                    spacing: 8

                    Rectangle {
                        Layout.preferredWidth: 210
                        Layout.fillHeight: true
                        color: palette.base
                        border.color: palette.mid
                        border.width: 1
                        radius: 3

                        ListView {
                            id: licenseList
                            anchors.fill: parent
                            anchors.margins: 4
                            clip: true
                            model: dialog.licenseEntries
                            boundsBehavior: Flickable.StopAtBounds
                            delegate: ItemDelegate {
                                id: licenseDelegate
                                required property var modelData
                                required property int index
                                width: ListView.view.width
                                text: modelData.title
                                highlighted: dialog.selectedLicense === index
                                onClicked: dialog.selectedLicense = index
                                contentItem: Text {
                                    text: licenseDelegate.text
                                    font: licenseDelegate.font
                                    color: licenseDelegate.highlighted ? licenseDelegate.palette.highlightedText : licenseDelegate.palette.text
                                    verticalAlignment: Text.AlignVCenter
                                    elide: Text.ElideRight
                                }
                                background: Rectangle {
                                    radius: 3
                                    color: licenseDelegate.highlighted ? licenseDelegate.palette.highlight : "transparent"
                                }
                            }
                        }
                    }

                    ScrollView {
                        id: licenseScroll
                        Layout.fillWidth: true
                        Layout.fillHeight: true
                        clip: true

                        TextArea {
                            id: licenseBody
                            width: licenseScroll.availableWidth
                            text: dialog.licenseEntries.length > 0
                                ? (dialog.licenseEntries[Math.max(0, Math.min(dialog.selectedLicense, dialog.licenseEntries.length - 1))].body || "")
                                : ""
                            readOnly: true
                            selectByMouse: true
                            wrapMode: TextEdit.Wrap
                            textFormat: TextEdit.PlainText
                            background: Rectangle {
                                color: palette.base
                                border.color: palette.mid
                                border.width: 1
                                radius: 3
                            }
                        }
                    }
                }
            }
        }

        RowLayout {
            Layout.fillWidth: true
            Item { Layout.fillWidth: true }
            Button {
                text: I18n.m("main.ok", "O")
                onClicked: dialog.close()
            }
        }
    }
}
