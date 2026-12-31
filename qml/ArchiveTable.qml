import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import io.github.rainfallworks.Antares
import "I18n.js" as I18n

Item {
    id: table
    property var rows: []
    property var columnKeys: []
    property var savedWidths: ({})
    property real tableScale: 1.0
    property var previews: ({})
    property var videoThumbnails: ({})
    property var previewTried: ({})
    property real previewSizeLimitBytes: -1
    property bool previewVideos: true
    property var selectedPaths: []
    property string sortKey: "name"
    property bool sortAscending: true
    property color baseColor: palette.base
    property color alternateColor: palette.alternateBase
    property color textColor: palette.text
    property color highlightColor: palette.highlight
    property color highlightTextColor: palette.highlightedText
    property color borderColor: palette.mid
    readonly property real scaleFactor: Math.max(0.5, Math.min(2.5, tableScale))
    readonly property int rowHeight: Math.max(18, Math.round(28 * scaleFactor))
    readonly property int headerHeight: Math.max(18, Math.round(28 * scaleFactor))
    readonly property real cellFontPointSize: Math.max(7, 9 * scaleFactor)
    readonly property int iconSize: Math.max(12, Math.round(20 * scaleFactor))
    readonly property int iconMargin: Math.max(2, Math.round(4 * scaleFactor))
    readonly property int cellTextMargin: Math.max(3, Math.round(6 * scaleFactor))
    readonly property int nameTextMargin: iconMargin + iconSize + cellTextMargin
    property int currentIndex: -1
    property int anchorIndex: -1

    signal selectionChanged(var paths)
    signal sortRequested(string key)
    signal columnVisibilityToggled(string key, bool visible)
    signal columnWidthsChanged(var widths)
    signal activateRequested()
    signal contextMenuRequested(real x, real y, string fullPath)
    signal previewsRequested(string entriesJson)
    signal dragOutRequested(var paths)

    readonly property var allColumns: [
        { key: "name", label: "main.name", width: 320, right: false },
        { key: "type", label: "main.type", width: 118, right: false },
        { key: "size", label: "main.size", width: 90, right: true },
        { key: "packedSize", label: "main.compressed_size", width: 100, right: true },
        { key: "ratio", label: "main.compression_ratio", width: 80, right: true },
        { key: "modified", label: "main.date_modified", width: 160, right: false },
        { key: "mode", label: "main.permissions", width: 110, right: false },
        { key: "owner", label: "main.owner", width: 90, right: false },
        { key: "group", label: "main.group", width: 90, right: false },
        { key: "crc32", label: "main.crc32", width: 100, right: false },
        { key: "encrypted", label: "main.encrypted", width: 70, right: false }
    ]
    property var widths: []

    function defaultWidth(key) {
        for (var i = 0; i < allColumns.length; ++i)
            if (allColumns[i].key === key) return allColumns[i].width;
        return 90;
    }
    function columnSpec(key) {
        for (var i = 0; i < allColumns.length; ++i)
            if (allColumns[i].key === key) return allColumns[i];
        return { key: key, label: key, width: 90, right: false };
    }
    function columnTitle(key) {
        return I18n.t(columnSpec(key).label);
    }
    function columnRightAligned(key) {
        return columnSpec(key).right;
    }
    function columnMinimumWidth() {
        var count = Math.max(1, columnKeys.length);
        return Math.max(8, Math.min(Math.round(60 * scaleFactor), Math.floor(Math.max(0, width) / count)));
    }
    function fitColumns() {
        if (!columnKeys || columnKeys.length === 0 || width <= 0) {
            widths = [];
            return;
        }
        var count = columnKeys.length;
        var available = Math.floor(width);
        var minimum = columnMinimumWidth();
        var desired = [];
        var total = 0;
        for (var i = 0; i < count; ++i) {
            var key = columnKeys[i];
            var wanted = Math.max(minimum, Number(savedWidths[key] || defaultWidth(key)) * scaleFactor);
            desired.push(wanted);
            total += wanted;
        }
        var target = [];
        if (total <= available) {
            target = desired.slice();
            target[0] += available - total;
        } else if (minimum * count >= available) {
            var each = Math.floor(available / count);
            var remainder = available % count;
            for (var j = 0; j < count; ++j) target.push(each + (j < remainder ? 1 : 0));
        } else {
            var base = minimum * count;
            var extra = available - base;
            var weights = 0;
            for (var k = 0; k < count; ++k) weights += Math.max(0, desired[k] - minimum);
            var allocated = 0;
            for (var m = 0; m < count; ++m) {
                var share = weights > 0 ? Math.floor(extra * Math.max(0, desired[m] - minimum) / weights) : 0;
                target.push(minimum + share);
                allocated += minimum + share;
            }
            target[0] += available - allocated;
        }
        widths = target;
    }
    function scheduleFit() {
        fitTimer.restart();
    }
    function applyColumnResize(index, desiredWidth) {
        if (index < 0 || index >= columnKeys.length || widths.length !== columnKeys.length) return;
        var count = columnKeys.length;
        var available = Math.floor(width);
        var minimum = columnMinimumWidth();
        var values = widths.slice();
        var oldWidth = values[index];
        var maximum = available - minimum * (count - 1);
        var target = Math.max(minimum, Math.min(maximum, Math.round(desiredWidth)));
        values[index] = target;
        var delta = target - oldWidth;
        var order = [];
        if (delta > 0) {
            for (var i = index + 1; i < count; ++i) order.push(i);
            for (var j = 0; j < index; ++j) order.push(j);
            var need = delta;
            var possible = 0;
            for (var p = 0; p < order.length; ++p) possible += Math.max(0, values[order[p]] - minimum);
            if (need > possible) {
                values[index] -= need - possible;
                need = possible;
            }
            for (var q = 0; q < order.length && need > 0; ++q) {
                var take = Math.min(need, Math.max(0, values[order[q]] - minimum));
                values[order[q]] -= take;
                need -= take;
            }
        } else if (delta < 0 && order.length === 0 && count > 1) {
            values[index > 0 ? index - 1 : 1] += -delta;
        } else if (delta < 0 && count > 1) {
            var receiver = index < count - 1 ? index + 1 : index - 1;
            values[receiver] += -delta;
        }
        var sum = 0;
        for (var s = 0; s < count; ++s) sum += values[s];
        if (sum !== available && count > 0) {
            if (sum < available) {
                values[0] += available - sum;
            } else {
                var excess = sum - available;
                for (var r = count - 1; r >= 0 && excess > 0; --r) {
                    var remove = Math.min(excess, Math.max(0, values[r] - minimum));
                    values[r] -= remove;
                    excess -= remove;
                }
            }
        }
        widths = values;
        var map = {};
        for (var c = 0; c < count; ++c) map[columnKeys[c]] = widths[c] / table.scaleFactor;
        columnWidthsChanged(map);
    }
    function displayText(row, key) {
        if (!row) return "";
        var entry = row.entry;
        if (key === "name") return row.name;
        if (key === "type") return fileType(entry);
        if (key === "size") return row.isDir ? "" : formatBytes(entry.size || 0);
        if (key === "packedSize") {
            var packed = integerOr(entry.packedSize, -1);
            return row.isDir || packed < 0 ? "" : formatBytes(packed);
        }
        if (key === "ratio") {
            var ratio = ratioValue(entry);
            return ratio < 0 ? "" : ratio.toFixed(1);
        }
        if (key === "modified") {
            var date = parseDate(entry.modified);
            return date ? Qt.formatDateTime(date, "yyyy-MM-dd HH:mm") : "";
        }
        if (key === "mode") return entry.mode || "";
        if (key === "owner") return entry.owner || "";
        if (key === "group") return entry.group || "";
        if (key === "crc32") return entry.crc32 || "";
        if (key === "encrypted") return entry.encrypted ? I18n.t("main.yes") : I18n.t("main.no");
        return "";
    }
    function integerOr(value, fallback) {
        return typeof value === "number" && isFinite(value) ? Math.trunc(value) : fallback;
    }
    function ratioValue(entry) {
        if (entry.isDirectory) return -1;
        var packed = integerOr(entry.packedSize, -1);
        var size = integerOr(entry.size, 0);
        if (packed <= 0 || size < 0) return -1;
        return size / packed;
    }
    function parseDate(text) {
        if (!text) return null;
        var date = new Date(text);
        return isNaN(date.getTime()) ? null : date;
    }
    function fileType(entry) {
        if (entry.isDirectory) return I18n.t("main.folder");
        var name = entry.name || "";
        var dot = name.lastIndexOf(".");
        var suffix = dot > 0 && dot < name.length - 1 ? name.slice(dot + 1).toUpperCase() : "";
        return suffix ? I18n.fmt("row.arg1_file", [suffix]) : I18n.t("main.file");
    }
    function formatBytes(bytes) {
        if (bytes === undefined || bytes === null || bytes < 0) return "";
        var units = ["B", "KiB", "MiB", "GiB", "TiB", "PiB"];
        var value = Number(bytes);
        var unit = 0;
        while (value >= 1024 && unit < units.length - 1) { value /= 1024; ++unit; }
        var digits = unit === 0 || value >= 100 ? 0 : 1;
        return value.toFixed(digits) + " " + units[unit];
    }
    function isImageName(name) {
        return /\.(png|jpe?g|gif|bmp|webp|svg|ico|tiff?|avif|heic|heif)$/i.test(name || "");
    }
    function isVideoName(name) {
        return /\.(mp4|m4v|mov|mkv|webm|avi|wmv|flv|mpg|mpeg|mpe|3gp|3g2|ts|m2ts|mts|ogv|vob)$/i.test(name || "");
    }
    function canPreview(row) {
        if (!row || row.isDir) return false;
        var size = integerOr(row.entry.size, 0);
        if (size < 0) return false;
        if (previewSizeLimitBytes >= 0 && size > previewSizeLimitBytes) return false;
        return isImageName(row.name) || (previewVideos && isVideoName(row.name));
    }
    function setSelection(paths) {
        selectedPaths = paths;
        selectionChanged(paths);
    }
    function toggleSelection(index) {
        var row = rows[index];
        if (!row) return;
        var list = selectedPaths.slice();
        var at = list.indexOf(row.fullPath);
        if (at >= 0) list.splice(at, 1); else list.push(row.fullPath);
        anchorIndex = index;
        currentIndex = index;
        setSelection(list);
    }
    function selectRange(index) {
        if (anchorIndex < 0 || anchorIndex >= rows.length) anchorIndex = index;
        var from = Math.min(anchorIndex, index);
        var to = Math.max(anchorIndex, index);
        var list = [];
        for (var i = from; i <= to; ++i) list.push(rows[i].fullPath);
        currentIndex = index;
        setSelection(list);
    }
    function selectDragRange(startIndex, endIndex, modifiers, baseSelection) {
        if (rows.length === 0) return;
        var from = Math.max(0, Math.min(rows.length - 1, startIndex));
        var to = Math.max(0, Math.min(rows.length - 1, endIndex));
        if (modifiers & Qt.ShiftModifier) {
            var origin = anchorIndex >= 0 && anchorIndex < rows.length ? anchorIndex : startIndex;
            from = Math.min(origin, endIndex);
            to = Math.max(origin, endIndex);
        } else if (from > to) {
            var swap = from;
            from = to;
            to = swap;
        }
        var range = [];
        for (var i = from; i <= to; ++i) range.push(rows[i].fullPath);
        var list = range;
        if (modifiers & Qt.ControlModifier) {
            list = Array.isArray(baseSelection) ? baseSelection.slice() : selectedPaths.slice();
            for (var j = 0; j < range.length; ++j) {
                if (list.indexOf(range[j]) < 0) list.push(range[j]);
            }
        }
        currentIndex = Math.max(0, Math.min(rows.length - 1, endIndex));
        if (!(modifiers & Qt.ShiftModifier)) anchorIndex = startIndex;
        setSelection(list);
    }
    function handleRowClick(index, mouse) {
        var row = rows[index];
        if (!row) return;
        if (mouse.button === Qt.RightButton) {
            if (selectedPaths.indexOf(row.fullPath) < 0) {
                anchorIndex = index;
                currentIndex = index;
                setSelection([row.fullPath]);
            }
            contextMenuRequested(mouse.x, mouse.y, row.fullPath);
            return;
        }
        if (mouse.button !== Qt.LeftButton) return;
        var modifiers = mouse.modifiers;
        if (modifiers & Qt.ControlModifier) {
            toggleSelection(index);
        } else if (modifiers & Qt.ShiftModifier) {
            selectRange(index);
        } else {
            anchorIndex = index;
            currentIndex = index;
            setSelection([row.fullPath]);
        }
    }
    function moveCurrent(delta) {
        if (rows.length === 0) return;
        var next = Math.max(0, Math.min(rows.length - 1, currentIndex < 0 ? 0 : currentIndex + delta));
        anchorIndex = next;
        currentIndex = next;
        setSelection([rows[next].fullPath]);
        list.positionViewAtIndex(next, ListView.Contain);
    }
    function schedulePreviews() {
        previewTimer.restart();
    }
    function focusTable() {
        list.forceActiveFocus();
    }
    function requestVisiblePreviews() {
        if (!rows || rows.length === 0 || list.height <= 0) return;
        var first = Math.max(0, Math.floor(list.contentY / rowHeight));
        var last = Math.min(rows.length - 1, Math.ceil((list.contentY + list.height) / rowHeight));
        var batch = [];
        for (var i = first; i <= last && batch.length < 24; ++i) {
            var row = rows[i];
            if (!row || !canPreview(row)) continue;
            if (previews[row.fullPath] !== undefined || previewTried[row.fullPath]) continue;
            batch.push(row.entry);
        }
        if (batch.length > 0) previewsRequested(JSON.stringify(batch));
    }

    onWidthChanged: scheduleFit()
    onColumnKeysChanged: scheduleFit()
    onSavedWidthsChanged: scheduleFit()
    onTableScaleChanged: { scheduleFit(); schedulePreviews(); }
    onRowsChanged: { scheduleFit(); schedulePreviews(); }
    Component.onCompleted: scheduleFit()

    Timer { id: fitTimer; interval: 0; onTriggered: table.fitColumns() }
    Timer { id: previewTimer; interval: 0; onTriggered: table.requestVisiblePreviews() }

    Rectangle {
        anchors.fill: parent
        color: table.baseColor
        border.color: table.borderColor
        border.width: 1
    }

    Item {
        id: header
        x: 1; y: 1
        width: parent.width - 2
        height: table.headerHeight
        z: 2

        Rectangle {
            anchors.fill: parent
            color: palette.button
            border.color: table.borderColor
            border.width: 1
        }

        Row {
            id: headerRow
            anchors.fill: parent
            anchors.margins: 1
            Repeater {
                model: table.columnKeys
                delegate: Item {
                    id: headerCell
                    required property int index
                    required property string modelData
                    property int columnIndex: index
                    width: columnIndex < table.widths.length ? table.widths[columnIndex] : 0
                    height: header.height - 2

                    Rectangle {
                        anchors.fill: parent
                        color: headerMouse.containsMouse ? palette.midlight : "transparent"
                    }
                    Text {
                        anchors.fill: parent
                        anchors.leftMargin: table.cellTextMargin
                        anchors.rightMargin: table.cellTextMargin
                        verticalAlignment: Text.AlignVCenter
                        horizontalAlignment: table.columnRightAligned(headerCell.modelData) ? Text.AlignRight : Text.AlignLeft
                        text: I18n.t(table.columnSpec(headerCell.modelData).label)
                            + (table.sortKey === headerCell.modelData ? (table.sortAscending ? "  ▲" : "  ▼") : "")
                        color: palette.buttonText
                        elide: Text.ElideRight
                        font.bold: table.sortKey === headerCell.modelData
                        font.pointSize: table.cellFontPointSize
                    }
                    MouseArea {
                        id: headerMouse
                        anchors.fill: parent
                        hoverEnabled: true
                        acceptedButtons: Qt.LeftButton | Qt.RightButton
                        onClicked: function(mouse) {
                            if (mouse.button === Qt.RightButton) {
                                headerMenu.popup()
                            } else {
                                table.sortRequested(headerCell.modelData)
                            }
                        }
                    }
                    Rectangle {
                        id: handle
                        width: Math.max(4, Math.round(7 * table.scaleFactor))
                        height: parent.height
                        anchors.right: parent.right
                        color: handleArea.pressed || handleArea.containsMouse ? table.borderColor : "transparent"
                        z: 3
                        MouseArea {
                            id: handleArea
                            anchors.fill: parent
                            hoverEnabled: true
                            cursorShape: Qt.SplitHCursor
                            property real startX: 0
                            property real startWidth: 0
                            onPressed: function(mouse) {
                                startX = mapToItem(table, mouse.x, 0).x;
                                startWidth = headerCell.width;
                            }
                            onPositionChanged: function(mouse) {
                                if (!pressed) return;
                                var current = mapToItem(table, mouse.x, 0).x;
                                table.applyColumnResize(headerCell.columnIndex, startWidth + current - startX);
                            }
                        }
                    }
                }
            }
        }

        Menu {
            id: headerMenu
            Repeater {
                model: table.allColumns
                delegate: MenuItem {
                    required property var modelData
                    text: I18n.t(modelData.label)
                    checkable: true
                    checked: table.columnKeys.indexOf(modelData.key) >= 0
                    enabled: modelData.key !== "name"
                    onTriggered: table.columnVisibilityToggled(modelData.key, checked)
                }
            }
        }
    }

    ListView {
        id: list
        anchors.left: parent.left
        anchors.right: parent.right
        anchors.top: header.bottom
        anchors.bottom: parent.bottom
        anchors.leftMargin: 1
        anchors.rightMargin: 1
        anchors.bottomMargin: 1
        clip: true
        focus: true
        model: table.rows
        boundsBehavior: Flickable.StopAtBounds
        ScrollBar.vertical: ScrollBar { policy: ScrollBar.AsNeeded }

        onContentYChanged: table.schedulePreviews()
        onHeightChanged: table.schedulePreviews()
        onMovementEnded: table.schedulePreviews()
        Keys.onPressed: function(event) {
            if (event.key === Qt.Key_Up) { table.moveCurrent(-1); event.accepted = true; }
            else if (event.key === Qt.Key_Down) { table.moveCurrent(1); event.accepted = true; }
            else if (event.key === Qt.Key_Home) { table.currentIndex = 0; table.anchorIndex = 0; if (table.rows.length) table.setSelection([table.rows[0].fullPath]); event.accepted = true; }
            else if (event.key === Qt.Key_End) { var n = table.rows.length - 1; if (n >= 0) { table.currentIndex = n; table.anchorIndex = n; table.setSelection([table.rows[n].fullPath]); } event.accepted = true; }
            else if (event.key === Qt.Key_Return || event.key === Qt.Key_Enter) { table.activateRequested(); event.accepted = true; }
        }

        delegate: Rectangle {
            id: rowItem
            required property int index
            required property var modelData
            width: list.width
            height: table.rowHeight
            color: {
                if (table.selectedPaths.indexOf(modelData.fullPath) >= 0) return table.highlightColor;
                return index % 2 === 0 ? table.baseColor : table.alternateColor;
            }

            Row {
                anchors.fill: parent
                Repeater {
                    model: table.columnKeys
                    delegate: Item {
                        id: cell
                        required property int index
                        required property string modelData
                        property int columnIndex: index
                        width: columnIndex < table.widths.length ? table.widths[columnIndex] : 0
                        height: rowItem.height
                        clip: true

                        Item {
                            id: rowIconContainer
                            visible: cell.modelData === "name"
                            x: table.iconMargin
                            anchors.verticalCenter: parent.verticalCenter
                            width: table.iconSize
                            height: table.iconSize

                            Image {
                                id: rowIcon
                                anchors.fill: parent
                                source: {
                                    if (rowItem.modelData.isDir) return "qrc:/icons/folder.svg";
                                    var previewMap = rowItem.modelData.isVideo ? table.videoThumbnails : table.previews;
                                    var previewUrl = previewMap[rowItem.modelData.fullPath];
                                    if (previewUrl) return previewUrl;
                                    return "qrc:/icons/file.svg";
                                }
                                fillMode: Image.PreserveAspectFit
                                asynchronous: true
                                sourceSize.width: table.iconSize * 2; sourceSize.height: table.iconSize * 2
                            }
                            Image {
                                visible: rowItem.modelData.isVideo === true
                                anchors.right: parent.right
                                anchors.bottom: parent.bottom
                                width: Math.max(10, Math.round(table.iconSize * 0.58))
                                height: width
                                source: "qrc:/icons/video.svg"
                                sourceSize.width: width * 2
                                sourceSize.height: width * 2
                            }
                        }
                        Text {
                            anchors.fill: parent
                            anchors.leftMargin: cell.modelData === "name" ? table.nameTextMargin : table.cellTextMargin
                            anchors.rightMargin: table.cellTextMargin
                            verticalAlignment: Text.AlignVCenter
                            horizontalAlignment: table.columnRightAligned(cell.modelData) ? Text.AlignRight : Text.AlignLeft
                            text: table.displayText(rowItem.modelData, cell.modelData)
                            color: table.selectedPaths.indexOf(rowItem.modelData.fullPath) >= 0 ? table.highlightTextColor : table.textColor
                            elide: Text.ElideRight
                            font.pointSize: table.cellFontPointSize
                        }
                    }
                }
            }

            MouseArea {
                anchors.fill: parent
                acceptedButtons: Qt.LeftButton | Qt.RightButton
                preventStealing: true
                property bool dragSelecting: false
                property bool dragOutStarted: false
                property bool suppressClick: false
                property int dragStartIndex: -1
                property real dragStartX: 0
                property real dragStartY: 0
                property var dragBaseSelection: []
                onPressed: function(mouse) {
                    dragSelecting = false;
                    dragOutStarted = false;
                    suppressClick = false;
                    if (mouse.button !== Qt.LeftButton) {
                        dragStartIndex = -1;
                        return;
                    }
                    dragStartIndex = rowItem.index;
                    dragBaseSelection = table.selectedPaths.slice();
                    var point = mapToItem(table, mouse.x, mouse.y);
                    dragStartX = point.x;
                    dragStartY = point.y;
                }
                onPositionChanged: function(mouse) {
                    if (!pressed || dragStartIndex < 0) return;
                    var point = mapToItem(table, mouse.x, mouse.y);
                    if (!dragSelecting && !dragOutStarted) {
                        if (Math.abs(point.x - dragStartX) < 4 && Math.abs(point.y - dragStartY) < 4) return;
                        suppressClick = true;
                        if (table.selectedPaths.indexOf(rowItem.modelData.fullPath) >= 0) {
                            dragOutStarted = true;
                            table.dragOutRequested(table.selectedPaths.slice());
                            return;
                        }
                        dragSelecting = true;
                    }
                    if (!dragSelecting) return;
                    var listPoint = mapToItem(list, mouse.x, mouse.y);
                    var target = Math.floor((listPoint.y + list.contentY) / table.rowHeight);
                    target = Math.max(0, Math.min(table.rows.length - 1, target));
                    table.selectDragRange(dragStartIndex, target, mouse.modifiers, dragBaseSelection);
                }
                onReleased: function(mouse) {
                    if (mouse.button === Qt.LeftButton) dragSelecting = false;
                }
                onCanceled: {
                    dragSelecting = false;
                    dragOutStarted = false;
                    dragStartIndex = -1;
                }
                onClicked: function(mouse) {
                    if (mouse.button === Qt.LeftButton && suppressClick) {
                        suppressClick = false;
                        return;
                    }
                    list.forceActiveFocus();
                    table.handleRowClick(rowItem.index, mouse);
                }
                onDoubleClicked: function(mouse) {
                    if (mouse.button === Qt.LeftButton) {
                        list.forceActiveFocus();
                        table.handleRowClick(rowItem.index, mouse);
                        table.activateRequested();
                    }
                }
            }
        }
    }

    Rectangle {
        anchors.top: header.bottom
        anchors.left: parent.left
        anchors.right: parent.right
        anchors.bottom: parent.bottom
        visible: table.rows.length === 0
        color: table.baseColor
        Text {
            anchors.centerIn: parent
            text: I18n.t("main.this_folder_is_empty")
            color: palette.placeholderText
            font.pointSize: Math.max(7, 10 * table.scaleFactor)
        }
    }
}
