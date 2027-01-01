import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import io.github.rainfallworks.Antares
import "I18n.js" as I18n

Dialog {
    id: dialog
    property var rows: []
    property bool loadingArchive: false
    property string archivePath: ""
    property var folderScan: null
    readonly property string processing: I18n.t("main.processing")
    property string iconSource: "qrc:/icons/app.svg"
    property string iconName: "application-x-archive"
    readonly property color iconColor: palette.buttonText

    modal: true
    standardButtons: Dialog.NoButton
    anchors.centerIn: Overlay.overlay
    width: Math.min(720, Overlay.overlay ? Overlay.overlay.width - 40 : 680)
    height: Math.min(640, Overlay.overlay ? Overlay.overlay.height - 40 : 600)

    function formatBytes(bytes) {
        if (bytes === undefined || bytes === null || bytes < 0) return "—";
        var units = ["B", "KiB", "MiB", "GiB", "TiB"];
        var value = Number(bytes), unit = 0;
        while (value >= 1024 && unit < units.length - 1) { value /= 1024; ++unit; }
        return value.toFixed(unit === 0 || value >= 100 ? 0 : 1) + " " + units[unit];
    }
    function yesNo(value) { return value ? I18n.t("main.yes") : I18n.t("main.no"); }
    function textOrDash(value) { return value ? String(value) : "—"; }
    function formatDate(value, shortFormat) {
        if (!value) return "—";
        var date = new Date(value);
        if (isNaN(date.getTime())) return "—";
        return Qt.formatDateTime(date, shortFormat ? "yyyy-MM-dd HH:mm" : "yyyy-MM-dd HH:mm");
    }
    function archiveRows(props, archivePath) {
        var rows = [];
        var pending = !props;
        props = props || {};
        function add(label, value) {
            var known = label === "main.archive_name" || label === "main.mime_type";
            rows.push({ label: I18n.t(label), value: pending && !known ? processing : value });
        }
        var name = archivePath || props.path || "";
        var modified = props.modified ? new Date(props.modified) : null;
        var packed = Number(props.packedSize || 0);
        add("main.archive_name", name);
        add("main.archive_type", props.archiveType || "");
        add("main.mime_type", App.archive_mime_type(name));
        add("main.compression_method", props.compression || "");
        add("main.read_only_mode", yesNo(!!props.readOnly));
        add("main.password_protected", yesNo(!!props.passwordProtected));
        add("main.multi_volume", yesNo(!!props.multiVolume));
        add("main.contains_comment", yesNo(!!props.hasComment));
        add("main.number_of_entries", I18n.fmt("main.arg1_files_arg2_folders", [props.fileCount || 0, props.folderCount || 0]));
        add("main.uncompressed_size", formatBytes(Number(props.unpackedSize || 0)));
        add("main.compressed_size", formatBytes(packed));
        add("main.compression_ratio", packed > 0 ? Number(props.compressionRatio || 0).toFixed(1) : "—");
        add("main.last_modified", modified && !isNaN(modified.getTime()) ? Qt.formatDateTime(modified, "yyyy-MM-dd HH:mm") : "—");
        add("main.md5_hash", props.md5 || processing);
        add("main.sha_1_hash", props.sha1 || processing);
        add("main.sha_256_hash", props.sha256 || processing);
        return rows;
    }
    function itemRows(item, counts) {
        var rows = [];
        function add(label, value) { rows.push({ label: I18n.t(label), value: value }); }
        var directory = !!item.isDirectory;
        var name = item.name || "";
        var dot = name.lastIndexOf(".");
        var suffix = dot > 0 && dot < name.length - 1 ? name.slice(dot + 1).toUpperCase() : "";
        var typeText = directory ? I18n.t("main.folder") : (suffix ? I18n.fmt("row.arg1_file", [suffix]) : I18n.t("main.file"));
        var size = Number(item.size || 0);
        var packed = typeof item.packedSize === "number" ? item.packedSize : -1;
        add("main.name", name);
        add("main.path", item.fullPath || "");
        add("main.type", typeText);
        if (directory) {
            add("main.number_of_entries", counts ? I18n.fmt("main.arg1_files_arg2_folders", [counts.files, counts.folders]) : processing);
        }
        add("main.size", directory ? "—" : formatBytes(size));
        add("main.compressed_size", (directory || packed < 0) ? "—" : formatBytes(packed));
        add("main.compression_ratio", (!directory && packed > 0 && size >= 0) ? (size / packed).toFixed(1) : "—");
        add("main.date_modified", formatDate(item.modified, true));
        add("main.permissions", textOrDash(item.mode));
        add("main.owner", textOrDash(item.owner));
        add("main.group", textOrDash(item.group));
        add("main.compression_method", textOrDash(item.method));
        add("main.crc32", textOrDash(item.crc32));
        add("main.encrypted", yesNo(!!item.encrypted));
        return rows;
    }
    function openArchive(path) {
        archivePath = path;
        title = I18n.fmt("main.properties_of_arg1_rainfall_antares", [App.file_name(path)]);
        iconSource = "qrc:/icons/app.svg";
        iconName = "application-x-archive";
        rows = archiveRows(null, path);
        progress.value = 0;
        progress.indeterminate = true;
        loadingArchive = true;
        open();
    }
    function finishArchive(props) {
        if (!loadingArchive) return;
        loadingArchive = false;
        rows = archiveRows(props, archivePath);
    }
    function openItem(item, icon, entries, iconThemeName) {
        title = I18n.fmt("main.properties_of_arg1_rainfall_antares", [item.name || ""]);
        iconSource = icon || (item.isDirectory ? "qrc:/icons/folder.svg" : "qrc:/icons/file.svg");
        iconName = iconThemeName || (item.isDirectory ? "folder" : "text-x-generic");
        rows = itemRows(item);
        if (item.isDirectory) {
            folderScan = { item: item, prefix: item.fullPath + "/", entries: entries,
                           index: 0, files: 0, folders: 0, seen: Object.create(null) };
        }
        open();
    }

    onAboutToHide: {
        folderScan = null;
        if (loadingArchive) {
            loadingArchive = false;
            App.cancel_current_job();
        }
    }

    Timer {
        interval: 120
        repeat: true
        running: dialog.loadingArchive
        onTriggered: {
            var state = JSON.parse(App.current_progress());
            if (!state.found || !state.properties) return;
            if (progress.indeterminate) dialog.rows = dialog.archiveRows(state.properties, dialog.archivePath);
            progress.indeterminate = state.total <= 0;
            if (state.total > 0) progress.value = state.done / state.total;
        }
    }
    Timer {
        // Scan the existing listing in batches, including implicit parent directories.
        interval: 1
        repeat: true
        running: dialog.folderScan !== null
        onTriggered: {
            var scan = dialog.folderScan;
            var end = Math.min(scan.index + 4096, scan.entries.length);
            for (; scan.index < end; ++scan.index) {
                var entry = scan.entries[scan.index];
                var path = entry.fullPath;
                if (!path || !path.startsWith(scan.prefix)) continue;
                if (!entry.isDirectory) {
                    ++scan.files;
                    path = path.slice(0, path.lastIndexOf("/"));
                }
                while (path.length >= scan.prefix.length && !scan.seen[path]) {
                    scan.seen[path] = true;
                    ++scan.folders;
                    path = path.slice(0, path.lastIndexOf("/"));
                }
            }
            if (scan.index === scan.entries.length) {
                dialog.rows = dialog.itemRows(scan.item, scan);
                dialog.folderScan = null;
            }
        }
    }

    contentItem: ColumnLayout {
        spacing: 12
        RowLayout {
            Layout.fillWidth: true
            Layout.fillHeight: true
            spacing: 14
            ScrollView {
                Layout.fillWidth: true
                Layout.fillHeight: true
                clip: true
                ColumnLayout {
                    width: Math.max(300, parent.width - 12)
                    spacing: 8
                    Repeater {
                        model: dialog.rows
                        delegate: RowLayout {
                            required property var modelData
                            Layout.fillWidth: true
                            spacing: 12
                            Label {
                                Layout.preferredWidth: 140
                                Layout.alignment: Qt.AlignTop
                                horizontalAlignment: Text.AlignRight
                                text: modelData.label
                                wrapMode: Text.Wrap
                            }
                            Label {
                                Layout.fillWidth: true
                                text: modelData.value
                                wrapMode: Text.WrapAnywhere
                                textFormat: Text.PlainText
                            }
                        }
                    }
                }
            }
            AppIcon {
                Layout.preferredWidth: 56
                Layout.preferredHeight: 56
                Layout.alignment: Qt.AlignTop
                themeIcon: dialog.iconName
                source: dialog.iconSource
                sourceSize.width: 56
                sourceSize.height: 56
                fillMode: Image.PreserveAspectFit
            }
        }
        RowLayout {
            Layout.fillWidth: true
            ProgressBar {
                id: progress
                visible: dialog.loadingArchive
                Layout.fillWidth: true
            }
            Item { visible: !dialog.loadingArchive; Layout.fillWidth: true }
            Button {
                text: dialog.loadingArchive ? I18n.m("main.cancel", "C") : I18n.m("main.ok", "O")
                highlighted: true
                onClicked: dialog.close()
            }
        }
    }
}
