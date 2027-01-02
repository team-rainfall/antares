import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import QtQuick.Dialogs
import QtCore
import io.github.rainfallworks.Antares
import "I18n.js" as I18n

ApplicationWindow {
    id: root
    visible: true
    width: 1080
    height: 700
    minimumWidth: 630
    minimumHeight: 410
    title: App.archive === "" ? "Rainfall Antares" : I18n.fmt("main.arg1_rainfall_antares", [App.file_name(App.archive)])

    property var allColumnKeys: ["name", "type", "size", "packedSize", "ratio", "modified", "mode", "owner", "group", "crc32", "encrypted"]
    property var entries: []
    property var previews: ({})
    property var previewTried: ({})
    property var videoThumbnails: ({})
    property var videoThumbnailQueue: []
    property var shellIcons: ({})
    property var selectedPaths: []
    readonly property var selectedPathSet: buildPathSet(selectedPaths)
    property string currentPath: ""
    property string searchText: ""
    property string sortKey: "name"
    property bool sortAscending: true
    property var visibleColumns: ["name", "type", "size", "modified"]
    property var columnWidths: ({})
    property bool showInformationPanel: true
    property var pendingJob: null
    property var pendingAddPaths: []
    property var passwordCallback: null
    readonly property var savedPasswords: parseArraySetting(passwordSettings.savedArchives, []).filter(function(item) {
        return item && typeof item.archive === "string" && item.archive.length > 0
            && typeof item.password === "string" && item.password.length > 0;
    })
    property bool previewInFlight: false
    property string queuedPreviewEntries: ""
    property var requestedPreviewPaths: []
    property string viewerStagingDir: ""
    property string folderDialogPurpose: ""
    property var renameTargets: []
    property string lastArchive: ""
    property real tableScale: 1.0
    property string viewMode: "normal"
    readonly property bool treeView: viewMode === "tree"
    property bool treeSearchVisible: false
    property var treeExpanded: ({})
    onViewModeChanged: {
        if (viewMode === "tree") setTreeSearchVisible(false);
    }
    property bool showProgressDetails: true
    property bool foldersFirst: true
    property bool mergeDirectoryChains: false
    property var backendOrder: ["rust-zip", "rust-tar", "sevenz-turbo", "rar-rs", "pigzpp", "arcmax", "xp3", "appimage", "antares", "isomage", "libarchive", "sevenzip"]
    property var disabledBackends: []
    readonly property var allBackends: ["rust-zip", "rust-tar", "sevenz-turbo", "rar-rs", "pigzpp", "arcmax", "xp3", "appimage", "antares", "isomage", "libarchive", "sevenzip"]
    readonly property var legacyBackendOrder: ["libarchive", "sevenzip", "rust-zip", "rust-tar"]
    property real tableWheelAccumulator: 0
    readonly property real minimumTableScale: 0.75
    readonly property real maximumTableScale: 2.0
    readonly property real previewSizeLimitBytes: behaviorSettings.previewSizeLimitEnabled
        ? Math.max(1, Math.min(1024, Math.round(Number(behaviorSettings.previewSizeLimitMb) || 32))) * 1024 * 1024
        : -1
    property var rows: buildRows(entries, currentPath, searchText, sortKey, sortAscending, treeView, treeExpanded, foldersFirst, mergeDirectoryChains)

    Settings {
        id: generalSettings
        property string language: ""
        property bool showInformationPanel: true
        property bool useImageViewer: true
        property string viewMode: "normal"
        property bool showProgressDetails: true
        property bool foldersFirst: true
        property bool mergeDirectoryChains: false
    }
    Settings {
        id: behaviorSettings
        category: "behavior"
        property bool allowCrcErrors: false
        property bool trailingSlashDirectories: true
        property bool previewSizeLimitEnabled: true
        property int previewSizeLimitMb: 32
        property bool previewVideos: true
        property string backendOrder: '["rust-zip","rust-tar","sevenz-turbo","rar-rs","pigzpp","arcmax","xp3","appimage","antares","isomage","libarchive","sevenzip"]'
        property string disabledBackends: "[]"
    }
    Settings {
        id: passwordSettings
        category: "passwords"
        property string savedArchives: "[]"
    }
    Settings {
        id: uiSettings
        category: "ui"
        property string visibleColumns: "name,type,size,modified"
        property string columnWidths: "{}"
        property string sortKey: "name"
        property bool sortAscending: true
        property int windowWidth: 1080
        property int windowHeight: 700
        property int windowX: -1
        property int windowY: -1
        property real tableScale: 1.0
    }

    // ------------------------------------------------------------------
    // Helpers
    // ------------------------------------------------------------------
    function t(source) { return I18n.t(source); }
    function fmt(source, args) { return I18n.fmt(source, args); }
    function parseVisibleColumns(text) {
        var saved = String(text || "").split(",").filter(function(item) { return item.length > 0; });
        var result = [];
        for (var i = 0; i < allColumnKeys.length; ++i) {
            var key = allColumnKeys[i];
            if (key === "name" || saved.indexOf(key) >= 0) result.push(key);
        }
        if (result.indexOf("name") < 0) result.unshift("name");
        if (result.length === 1 && saved.length === 0) return ["name", "type", "size", "modified"];
        return result.length > 1 || saved.indexOf("name") >= 0 ? result : ["name", "type", "size", "modified"];
    }
    function buildPathSet(paths) {
        var result = ({});
        if (!Array.isArray(paths)) return result;
        for (var i = 0; i < paths.length; ++i) result[paths[i]] = true;
        return result;
    }
    function parseColumnWidths(text) {
        try {
            var value = JSON.parse(text || "{}");
            if (value && typeof value === "object") return value;
        } catch (error) {}
        return ({});
    }
    function normalizeTableScale(value) {
        var numeric = Number(value);
        if (!isFinite(numeric) || numeric <= 0) numeric = 1.0;
        numeric = Math.round(numeric * 20) / 20;
        return Math.max(minimumTableScale, Math.min(maximumTableScale, numeric));
    }
    function setTableScale(value) {
        var next = normalizeTableScale(value);
        if (Math.abs(root.tableScale - next) > 0.0001) root.tableScale = next;
        uiSettings.tableScale = next;
    }
    function adjustTableScale(delta) {
        setTableScale(root.tableScale + delta);
    }
    function handleTableWheel(globalX, globalY, angleDeltaY) {
        if (!archiveTable || !archiveTable.visible || App.archive === "") return false;
        var point = archiveTable.mapFromGlobal(globalX, globalY);
        if (!point || point.x < 0 || point.y < 0 || point.x > archiveTable.width || point.y > archiveTable.height) return false;
        if (angleDeltaY === 0) return true;
        tableWheelAccumulator += angleDeltaY;
        while (Math.abs(tableWheelAccumulator) >= 120) {
            var direction = tableWheelAccumulator > 0 ? 1 : -1;
            tableWheelAccumulator -= direction * 120;
            root.adjustTableScale(direction * 0.1);
        }
        return true;
    }
    function handleTableWheelPan(globalX, globalY, angleDeltaX, angleDeltaY, shift) {
        if (!root.treeView || !archiveTable || !archiveTable.visible) return false;
        var point = archiveTable.mapFromGlobal(globalX, globalY);
        if (!point || point.x < 0 || point.y < 0 || point.x > archiveTable.width || point.y > archiveTable.height) return false;
        var delta = angleDeltaX !== 0 ? angleDeltaX : (shift ? angleDeltaY : 0);
        if (delta === 0) return false;
        return archiveTable.panHorizontal(delta);
    }
    function parseArraySetting(text, fallback) {
        try {
            var value = JSON.parse(text || "[]");
            if (Array.isArray(value)) return value;
        } catch (error) {}
        return fallback.slice();
    }
    function canonicalBackendId(id) {
        var value = String(id || "");
        if (value === "flatpak" || value === "asar" || value === "electron-asar" || value === "electron_asar") return "antares";
        return value;
    }
    function normalizeBackendOrder(order) {
        var result = [];
        if (Array.isArray(order)) {
            for (var i = 0; i < order.length; ++i) {
                var id = canonicalBackendId(order[i]);
                if (allBackends.indexOf(id) >= 0 && result.indexOf(id) < 0) result.push(id);
            }
        }
        var isLegacyDefault = result.length === legacyBackendOrder.length;
        if (isLegacyDefault) {
            for (var k = 0; k < legacyBackendOrder.length; ++k) {
                if (result[k] !== legacyBackendOrder[k]) { isLegacyDefault = false; break; }
            }
        }
        if (isLegacyDefault || result.join(",") === "rust-zip,rust-tar,libarchive,sevenzip"
                || result.join(",") === "rust-zip,rust-tar,sevenz-turbo,pigzpp,libarchive,sevenzip")
            return allBackends.slice();
        // Add new specialized readers without reordering existing preferences.
        for (var id of ["rar-rs", "arcmax", "xp3", "appimage", "antares", "isomage"]) {
            if (result.indexOf(id) >= 0) continue;
            var firstGeneric = result.findIndex(function(id) { return id === "libarchive" || id === "sevenzip"; });
            if (firstGeneric >= 0) result.splice(firstGeneric, 0, id);
        }
        for (var j = 0; j < allBackends.length; ++j) {
            if (result.indexOf(allBackends[j]) < 0) result.push(allBackends[j]);
        }
        return result;
    }
    function normalizeDisabledBackends(disabled) {
        var result = [];
        if (Array.isArray(disabled)) {
            for (var i = 0; i < disabled.length; ++i) {
                var id = canonicalBackendId(disabled[i]);
                if (allBackends.indexOf(id) >= 0 && result.indexOf(id) < 0) result.push(id);
            }
        }
        return result;
    }
    function applyBackends(order, disabled) {
        backendOrder = normalizeBackendOrder(order);
        disabledBackends = normalizeDisabledBackends(disabled);
        behaviorSettings.backendOrder = JSON.stringify(backendOrder);
        behaviorSettings.disabledBackends = JSON.stringify(disabledBackends);
        App.set_backends(JSON.stringify(backendOrder), JSON.stringify(disabledBackends));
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
    function directoryOfPath(path) {
        var text = String(path || "");
        var slash = Math.max(text.lastIndexOf("/"), text.lastIndexOf("\\"));
        if (slash < 0) return "";
        var directory = slash === 0 ? text.charAt(0) : text.slice(0, slash);
        if (/^[A-Za-z]:$/.test(directory)) directory += text.charAt(slash);
        return directory;
    }
    function integerOr(value, fallback) {
        return typeof value === "number" && isFinite(value) ? Math.trunc(value) : fallback;
    }
    function parseDate(text) {
        if (!text) return null;
        var date = new Date(text);
        return isNaN(date.getTime()) ? null : date;
    }
    function ratioValue(entry) {
        if (entry.isDirectory) return -1;
        var packed = integerOr(entry.packedSize, -1);
        var size = integerOr(entry.size, 0);
        if (packed <= 0 || size < 0) return -1;
        return size / packed;
    }
    function isImageName(name) {
        return /\.(png|jpe?g|gif|bmp|webp|svg|ico|tiff?|avif|heic|heif)$/i.test(name || "");
    }
    function isVideoName(name) {
        return /\.(mp4|m4v|mov|mkv|webm|avi|wmv|flv|mpg|mpeg|mpe|3gp|3g2|ts|m2ts|mts|ogv|vob)$/i.test(name || "");
    }
    function previewThumbnailPath(fileUrl) {
        var path = urlToPath(fileUrl);
        var slash = Math.max(path.lastIndexOf("/"), path.lastIndexOf("\\"));
        var directory = slash >= 0 ? path.slice(0, slash + 1) : "";
        var base = slash >= 0 ? path.slice(slash + 1) : path;
        return directory + base + "-thumb.png";
    }
    function enqueueVideoThumbnail(fullPath, fileUrl) {
        if (!fullPath || !fileUrl || !behaviorSettings.previewVideos) return;
        var item = {
            fullPath: fullPath,
            fileUrl: fileUrl,
            thumbnailPath: previewThumbnailPath(fileUrl)
        };
        if (videoThumbnailLoader.item) {
            videoThumbnailLoader.item.enqueue(item);
        } else {
            videoThumbnailQueue = videoThumbnailQueue.concat([item]);
            videoThumbnailLoader.active = true;
        }
    }
    function setVideoThumbnailUrl(fullPath, thumbnailUrl) {
        if (!behaviorSettings.previewVideos || !thumbnailUrl) return;
        var next = {};
        for (var key in videoThumbnails) next[key] = videoThumbnails[key];
        next[fullPath] = thumbnailUrl;
        videoThumbnails = next;
    }
    function setVideoThumbnail(fullPath, thumbnailPath) {
        setVideoThumbnailUrl(fullPath, App.file_url(thumbnailPath));
    }
    function resetVideoThumbnails() {
        videoThumbnails = ({});
        videoThumbnailQueue = [];
        if (videoThumbnailLoader.item) videoThumbnailLoader.item.clear();
    }
    function fileIconKey(name) {
        var text = String(name || "");
        var dot = text.lastIndexOf(".");
        if (dot <= 0 || dot === text.length - 1) return "__none__";
        return text.slice(dot + 1).toLowerCase();
    }
    function requestShellIcons(entriesJson) {
        var list = [];
        try { list = JSON.parse(entriesJson || "[]"); } catch (error) { list = []; }
        if (!Array.isArray(list) || list.length === 0) return;
        var next = {};
        for (var existing in shellIcons) next[existing] = shellIcons[existing];
        var changed = false;
        for (var i = 0; i < list.length; ++i) {
            var item = list[i];
            if (!item || !item.name) continue;
            var key = item.key || fileIconKey(item.name);
            if (Object.prototype.hasOwnProperty.call(next, key)) continue;
            var path = App.shell_icon_file(item.name);
            next[key] = path ? App.file_url(path) : "";
            changed = true;
        }
        if (changed) shellIcons = next;
    }
    function withinPreviewSizeLimit(entry) {
        var limit = root.previewSizeLimitBytes;
        if (limit < 0) return true;
        var size = integerOr(entry && entry.size, 0);
        return size >= 0 && size <= limit;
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
    function fileTypeText(entry) {
        if (entry.isDirectory) return t("main.folder");
        var suffix = App.file_suffix(entry.name || "").toUpperCase();
        return suffix ? fmt("row.arg1_file", [suffix]) : t("main.file");
    }
    function displayValue(row, key) {
        if (!row) return "";
        var entry = row.entry;
        if (key === "name") return row.name;
        if (key === "type") return fileTypeText(entry);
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
        if (key === "encrypted") return entry.encrypted ? t("main.yes") : t("main.no");
        return "";
    }
    function compareRows(a, b, key, ascending, foldersFirst) {
        if (foldersFirst && a.isDir !== b.isDir) return a.isDir ? -1 : 1;
        var result = 0;
        if (key === "name") {
            result = a.lowerName < b.lowerName ? -1 : a.lowerName > b.lowerName ? 1 : 0;
        } else if (key === "size" || key === "packedSize" || key === "ratio" || key === "modified" || key === "encrypted") {
            result = a.sortValue - b.sortValue;
        } else {
            var sa = a.sortText || "";
            var sb = b.sortText || "";
            result = sa < sb ? -1 : sa > sb ? 1 : 0;
            if (result === 0) {
                result = a.lowerName < b.lowerName ? -1 : a.lowerName > b.lowerName ? 1 : 0;
            }
        }
        return ascending ? result : -result;
    }
    function decorateRow(item, fullPath, depth, hasChildren, expanded, displayName) {
        var itemName = displayName !== undefined ? displayName : (item.name || "");
        var lowerName = String(itemName).toLowerCase();
        var isDir = !!item.isDirectory;
        var row = {
            entry: item,
            fullPath: fullPath,
            name: itemName,
            isDir: isDir,
            isVideo: !isDir && isVideoName(itemName),
            lowerName: lowerName,
            depth: depth || 0,
            hasChildren: !!hasChildren,
            treeExpanded: isDir && !!hasChildren && !!expanded
        };
        if (sortKey === "size") row.sortValue = integerOr(item.size, 0);
        else if (sortKey === "packedSize") row.sortValue = integerOr(item.packedSize, -1);
        else if (sortKey === "ratio") row.sortValue = ratioValue(item);
        else if (sortKey === "modified") {
            var modifiedDate = parseDate(item.modified);
            row.sortValue = modifiedDate ? modifiedDate.getTime() : 0;
        } else if (sortKey === "encrypted") row.sortValue = item.encrypted ? 1 : 0;
        else if (sortKey !== "name") row.sortText = displayValue(row, sortKey).toLowerCase();
        return row;
    }
    function buildTreeRows(entries, currentPath, searchText, sortKey, sortAscending, expandedPaths, foldersFirst, mergeChains) {
        var prefix = currentPath ? currentPath + "/" : "";
        var list = Array.isArray(entries) ? entries : [];
        var nodes = ({});
        var parents = ({});
        var children = ({});
        var childSeen = ({});
        var order = [];
        function addChild(parent, path) {
            if (!children[parent]) children[parent] = [];
            if (!childSeen[parent]) childSeen[parent] = ({});
            if (!childSeen[parent][path]) {
                childSeen[parent][path] = true;
                children[parent].push(path);
            }
        }
        for (var i = 0; i < list.length; ++i) {
            var entry = list[i];
            if (!entry) continue;
            var path = entry.fullPath || "";
            if (path.indexOf(prefix) !== 0 || path === currentPath) continue;
            var relative = path.slice(prefix.length);
            if (!relative) continue;
            var parts = relative.split("/");
            var current = currentPath;
            for (var p = 0; p < parts.length; ++p) {
                var part = parts[p];
                if (!part) continue;
                var full = current ? current + "/" + part : part;
                var isFinal = p === parts.length - 1;
                if (!nodes[full]) {
                    nodes[full] = isFinal ? entry : {
                        fullPath: full,
                        name: part,
                        isDirectory: true
                    };
                    parents[full] = current;
                    order.push(full);
                    addChild(current, full);
                } else if (isFinal) {
                    nodes[full] = entry;
                }
                current = full;
            }
        }
        var searchLower = searchText ? String(searchText).toLowerCase() : "";
        var hasSearch = searchLower.length > 0;
        var subtreeMatch = ({});
        if (hasSearch) {
            for (var s = 0; s < order.length; ++s) {
                var sp = order[s];
                var sn = String(nodes[sp].name || sp.slice(sp.lastIndexOf("/") + 1)).toLowerCase();
                if (sn.indexOf(searchLower) >= 0) subtreeMatch[sp] = true;
            }
            var sortedPaths = order.slice();
            sortedPaths.sort(function(a, b) { return b.length - a.length; });
            for (var m = 0; m < sortedPaths.length; ++m) {
                var mp = sortedPaths[m];
                if (!subtreeMatch[mp]) continue;
                var parentPath = parents[mp];
                if (parentPath && parentPath !== currentPath && nodes[parentPath]) {
                    subtreeMatch[parentPath] = true;
                }
            }
        }
        var visibleChildren = ({});
        var visibleChildCount = ({});
        for (var v = 0; v <= order.length; ++v) {
            var vp = v === 0 ? currentPath : order[v - 1];
            var vkids = children[vp] || [];
            var visible = [];
            for (var w = 0; w < vkids.length; ++w) {
                if (!hasSearch || subtreeMatch[vkids[w]]) visible.push(vkids[w]);
            }
            visibleChildren[vp] = visible;
            visibleChildCount[vp] = visible.length;
        }
        var expandedMap = expandedPaths && typeof expandedPaths === "object" ? expandedPaths : ({});
        var result = [];
        function resolveChain(startPath) {
            var tailPath = startPath;
            var tailItem = nodes[tailPath];
            var names = [tailItem && tailItem.name ? tailItem.name : startPath.slice(startPath.lastIndexOf("/") + 1)];
            if (mergeChains && tailItem && tailItem.isDirectory) {
                var guard = 0;
                while (guard++ < 10000) {
                    if (visibleChildCount[tailPath] !== 1) break;
                    var nextPath = visibleChildren[tailPath][0];
                    var nextItem = nodes[nextPath];
                    if (!nextItem || !nextItem.isDirectory) break;
                    names.push(nextItem.name || nextPath.slice(nextPath.lastIndexOf("/") + 1));
                    tailPath = nextPath;
                    tailItem = nextItem;
                }
            }
            return {
                tailPath: tailPath,
                displayName: names.length > 1 ? names.join("/") + "/" : names[0]
            };
        }
        function emitChildren(parentPath, depth) {
            var kids = visibleChildren[parentPath] || [];
            var levelRows = [];
            for (var k = 0; k < kids.length; ++k) {
                var childPath = kids[k];
                var item = nodes[childPath];
                if (!item) continue;
                var chain = resolveChain(childPath);
                var isDir = !!item.isDirectory;
                var hasChildren = isDir && visibleChildCount[chain.tailPath] > 0;
                var expanded = isDir && hasChildren &&
                    ((hasSearch && subtreeMatch[childPath]) || !!expandedMap[childPath]);
                var row = decorateRow(item, childPath, depth, hasChildren, expanded, chain.displayName);
                row.childrenPath = chain.tailPath;
                levelRows.push(row);
            }
            levelRows.sort(function(a, b) { return compareRows(a, b, sortKey, sortAscending, foldersFirst); });
            for (var r = 0; r < levelRows.length; ++r) {
                var currentRow = levelRows[r];
                result.push(currentRow);
                if (currentRow.isDir && currentRow.hasChildren && currentRow.treeExpanded) {
                    emitChildren(currentRow.childrenPath || currentRow.fullPath, depth + 1);
                }
            }
        }
        emitChildren(currentPath, 0);
        return result;
    }
    function buildRows(entries, currentPath, searchText, sortKey, sortAscending, treeMode, expandedPaths, foldersFirst, mergeChains) {
        if (treeMode) return buildTreeRows(entries, currentPath, searchText, sortKey, sortAscending, expandedPaths, foldersFirst, mergeChains);
        var prefix = currentPath ? currentPath + "/" : "";
        var visible = ({});
        var order = [];
        var list = Array.isArray(entries) ? entries : [];
        for (var i = 0; i < list.length; ++i) {
            var entry = list[i];
            if (!entry) continue;
            var path = entry.fullPath || "";
            if (path.indexOf(prefix) !== 0 || path === currentPath) continue;
            var relative = path.slice(prefix.length);
            var slash = relative.indexOf("/");
            if (slash < 0) {
                if (!visible[path]) order.push(path);
                visible[path] = entry;
            } else {
                var name = relative.slice(0, slash);
                var directory = prefix + name;
                if (!visible[directory]) {
                    visible[directory] = { fullPath: directory, name: name, isDirectory: true };
                    order.push(directory);
                }
            }
        }
        var searchLower = searchText ? String(searchText).toLowerCase() : "";
        var rows = [];
        for (var j = 0; j < order.length; ++j) {
            var item = visible[order[j]];
            if (!item) continue;
            var itemName = item.name || "";
            var lowerName = String(itemName).toLowerCase();
            if (searchLower && lowerName.indexOf(searchLower) < 0) continue;
            var fullPath = item.fullPath || "";
            var row = decorateRow(item, fullPath, 0, false, false);
            rows.push(row);
        }
        rows.sort(function(a, b) { return compareRows(a, b, sortKey, sortAscending, foldersFirst); });
        return rows;
    }
    function selectedItems() {
        if (!selectedPaths || selectedPaths.length === 0) return [];
        var items = [];
        var selected = selectedPathSet;
        for (var i = 0; i < rows.length; ++i) {
            if (selected[rows[i].fullPath]) items.push(rows[i].entry);
        }
        return items;
    }
    function selectedRows() {
        if (!selectedPaths || selectedPaths.length === 0) return [];
        var items = [];
        var selected = selectedPathSet;
        for (var i = 0; i < rows.length; ++i)
            if (selected[rows[i].fullPath]) items.push(rows[i]);
        return items;
    }
    function firstSelectedRow() {
        if (!selectedPaths || selectedPaths.length === 0) return null;
        var selected = selectedPathSet;
        for (var i = 0; i < rows.length; ++i) {
            if (selected[rows[i].fullPath]) return rows[i];
        }
        return null;
    }
    function iconForRow(row, previewsMap, thumbnailsMap) {
        if (!row) return "qrc:/icons/file.svg";
        if (row.isDir) return "qrc:/icons/folder.svg";
        var images = previewsMap !== undefined ? previewsMap : root.previews;
        var videos = thumbnailsMap !== undefined ? thumbnailsMap : root.videoThumbnails;
        if (row.isVideo && videos[row.fullPath]) return videos[row.fullPath];
        if (images[row.fullPath]) return images[row.fullPath];
        var shellUrl = root.shellIcons[root.fileIconKey(row.name || row.fullPath)];
        if (shellUrl) return shellUrl;
        return "qrc:/icons/file.svg";
    }
    function themeIconForRow(row, previewsMap, thumbnailsMap) {
        if (!row) return "";
        if (row.isDir) return "folder";
        var images = previewsMap !== undefined ? previewsMap : root.previews;
        var videos = thumbnailsMap !== undefined ? thumbnailsMap : root.videoThumbnails;
        if (row.isVideo && videos[row.fullPath]) return "";
        if (images[row.fullPath]) return "";
        var shellUrl = root.shellIcons[root.fileIconKey(row.name || row.fullPath)];
        if (shellUrl) return "";
        return "text-x-generic";
    }
    function buildCrumbs(path) {
        var crumbs = [{ name: t("main.archive_root"), path: "", current: false }];
        var parts = String(path || "").split("/").filter(function(part) { return part.length > 0; });
        var prefix = "";
        for (var i = 0; i < parts.length; ++i) {
            prefix = prefix ? prefix + "/" + parts[i] : parts[i];
            crumbs.push({ name: parts[i], path: prefix, current: false });
        }
        if (crumbs.length > 0) crumbs[crumbs.length - 1].current = true;
        return crumbs;
    }
    function displayCrumbs(crumbs) {
        if (crumbs.length <= 4) return crumbs;
        var result = [crumbs[0]];
        var start = crumbs.length - 2;
        var hidden = [];
        for (var i = 1; i < start; ++i) hidden.push(crumbs[i]);
        result.push({ ellipsis: true, hidden: hidden });
        for (var j = start; j < crumbs.length; ++j) result.push(crumbs[j]);
        return result;
    }
    readonly property var crumbs: buildCrumbs(currentPath)
    readonly property var displayedCrumbs: displayCrumbs(crumbs)
    readonly property var currentSelectedRow: firstSelectedRow()

    // ------------------------------------------------------------------
    // Settings and controller wiring
    // ------------------------------------------------------------------
    function loadSettings() {
        visibleColumns = parseVisibleColumns(uiSettings.visibleColumns);
        columnWidths = parseColumnWidths(uiSettings.columnWidths);
        sortKey = uiSettings.sortKey || "name";
        sortAscending = uiSettings.sortAscending !== false;
        viewMode = generalSettings.viewMode === "tree" ? "tree" : "normal";
        generalSettings.viewMode = viewMode;
        showProgressDetails = generalSettings.showProgressDetails !== false;
        foldersFirst = generalSettings.foldersFirst !== false;
        mergeDirectoryChains = generalSettings.mergeDirectoryChains === true;
        showInformationPanel = generalSettings.showInformationPanel !== false;
        tableScale = normalizeTableScale(uiSettings.tableScale > 0 ? uiSettings.tableScale : 1.0);
        uiSettings.tableScale = tableScale;
        backendOrder = normalizeBackendOrder(parseArraySetting(behaviorSettings.backendOrder, allBackends));
        behaviorSettings.backendOrder = JSON.stringify(backendOrder);
        disabledBackends = normalizeDisabledBackends(parseArraySetting(behaviorSettings.disabledBackends, []));
        behaviorSettings.disabledBackends = JSON.stringify(disabledBackends);
        behaviorSettings.previewSizeLimitMb = Math.max(1, Math.min(1024, Math.round(Number(behaviorSettings.previewSizeLimitMb) || 32)));
        if (uiSettings.windowWidth >= minimumWidth) width = uiSettings.windowWidth;
        if (uiSettings.windowHeight >= minimumHeight) height = uiSettings.windowHeight;
        if (uiSettings.windowX >= 0 && uiSettings.windowY >= 0) {
            x = uiSettings.windowX;
            y = uiSettings.windowY;
        }
    }
    function applySettings(language, showInfo, allowCrc, trailingSlash, scale, order, disabled, previewLimit, previewLimitMb, previewVideos, viewModeValue, progressDetailsValue, foldersFirstValue, mergeChainsValue) {
        var previousLimit = root.previewSizeLimitBytes;
        var previousVideos = behaviorSettings.previewVideos;
        generalSettings.language = language;
        generalSettings.showInformationPanel = showInfo;
        generalSettings.useImageViewer = settingsDialog.useImageViewer;
        viewMode = viewModeValue === "tree" ? "tree" : "normal";
        generalSettings.viewMode = viewMode;
        showProgressDetails = progressDetailsValue !== false;
        generalSettings.showProgressDetails = showProgressDetails;
        foldersFirst = foldersFirstValue !== false;
        generalSettings.foldersFirst = foldersFirst;
        mergeDirectoryChains = mergeChainsValue === true;
        generalSettings.mergeDirectoryChains = mergeDirectoryChains;
        behaviorSettings.allowCrcErrors = allowCrc;
        behaviorSettings.trailingSlashDirectories = trailingSlash;
        behaviorSettings.previewSizeLimitEnabled = previewLimit;
        behaviorSettings.previewSizeLimitMb = Math.max(1, Math.min(1024, Math.round(Number(previewLimitMb) || 32)));
        behaviorSettings.previewVideos = previewVideos;
        showInformationPanel = showInfo;
        setTableScale(scale);
        applyBackends(order, disabled);
        App.set_behavior(allowCrc, trailingSlash);
        App.set_preview_options(behaviorSettings.previewSizeLimitEnabled, behaviorSettings.previewSizeLimitMb);
        if (previousLimit !== root.previewSizeLimitBytes || previousVideos !== behaviorSettings.previewVideos) {
            root.previews = ({});
            root.previewTried = ({});
            root.resetVideoThumbnails();
            Qt.callLater(function() { archiveTable.schedulePreviews(); });
        }
        App.apply_language(language, Qt.locale().name);
    }
    function openSettings() {
        settingsDialog.useImageViewer = generalSettings.useImageViewer;
        settingsDialog.openSettings(generalSettings.language, showInformationPanel,
            behaviorSettings.allowCrcErrors, behaviorSettings.trailingSlashDirectories, root.tableScale,
            root.backendOrder, root.disabledBackends, behaviorSettings.previewSizeLimitEnabled,
            behaviorSettings.previewSizeLimitMb, behaviorSettings.previewVideos, root.viewMode,
            root.showProgressDetails, root.foldersFirst, root.mergeDirectoryChains);
    }
    function toggleInformationPanel() {
        showInformationPanel = !showInformationPanel;
        generalSettings.showInformationPanel = showInformationPanel;
    }
    function setTreeSearchVisible(visible) {
        treeSearchVisible = visible && root.treeView;
        if (treeSearchVisible) {
            Qt.callLater(function() {
                searchField.forceActiveFocus();
                searchField.selectAll();
            });
        } else if (root.treeView && searchField.text.length > 0) {
            searchField.text = "";
            root.searchText = "";
        }
    }
    function toggleTreeSearch() {
        setTreeSearchVisible(!treeSearchVisible);
    }
    function focusSearch() {
        if (root.treeView) {
            setTreeSearchVisible(true);
            return;
        }
        searchField.forceActiveFocus();
        searchField.selectAll();
    }

    Component.onCompleted: {
        loadSettings();
        App.set_behavior(behaviorSettings.allowCrcErrors, behaviorSettings.trailingSlashDirectories);
        App.set_preview_options(behaviorSettings.previewSizeLimitEnabled, behaviorSettings.previewSizeLimitMb);
        App.set_backends(JSON.stringify(root.backendOrder), JSON.stringify(root.disabledBackends));
        App.apply_language(generalSettings.language, Qt.locale().name);
        var initial = App.initial_archive_path();
        if (initial) {
            var extractHere = App.initial_extract_here();
            Qt.callLater(function() { root.openArchive(initial, extractHere); });
        } else {
            var createPaths = [];
            try { createPaths = JSON.parse(App.initial_create_paths() || "[]"); } catch (error) { createPaths = []; }
            if (Array.isArray(createPaths) && createPaths.length > 0) {
                Qt.callLater(function() { createWizard.openWizard(createPaths); });
            }
        }
    }
    onClosing: function(close) {
        if (App.busy) {
            close.accepted = false;
            return;
        }
        uiSettings.windowWidth = width;
        uiSettings.windowHeight = height;
        uiSettings.windowX = x;
        uiSettings.windowY = y;
        uiSettings.visibleColumns = visibleColumns.join(",");
        uiSettings.columnWidths = JSON.stringify(columnWidths);
        uiSettings.sortKey = sortKey;
        uiSettings.sortAscending = sortAscending;
        uiSettings.tableScale = root.tableScale;
    }

    Connections {
        target: App
        function onEntries_jsonChanged() {
            var archiveChanged = root.lastArchive !== App.archive;
            root.lastArchive = App.archive;
            root.entries = JSON.parse(App.entries_json || "[]");
            root.previews = ({});
            root.previewTried = ({});
            root.resetVideoThumbnails();
            root.previewInFlight = false;
            root.queuedPreviewEntries = "";
            root.selectedPaths = [];
            root.currentPath = App.current_path;
            if (archiveChanged) {
                root.searchText = "";
                root.treeExpanded = ({});
                if (searchField.text.length > 0) searchField.text = "";
            }
            Qt.callLater(function() { archiveTable.focusTable(); archiveTable.schedulePreviews(); });
        }
        function onCurrent_pathChanged() {
            root.currentPath = App.current_path;
            root.selectedPaths = [];
        }
        function onJob_finished(kind, responseJson) {
            root.handleJobFinished(kind, responseJson);
        }
        function onPreviews_ready(payload) {
            root.handlePreviewsReady(payload);
        }
    }

    function passwordArchiveKey(path) {
        var absolute = App.absolute_path(path);
        return Qt.platform.os === "windows" ? absolute.replace(/\\/g, "/").toLowerCase() : absolute;
    }
    function savedArchivePassword(path) {
        var key = passwordArchiveKey(path);
        for (var i = 0; i < savedPasswords.length; ++i) {
            if (passwordArchiveKey(savedPasswords[i].archive) === key) return savedPasswords[i].password;
        }
        return "";
    }
    function saveArchivePassword(path, password) {
        var key = passwordArchiveKey(path);
        var next = savedPasswords.filter(function(item) { return passwordArchiveKey(item.archive) !== key; });
        next.push({ archive: App.absolute_path(path), password: password });
        passwordSettings.savedArchives = JSON.stringify(next);
        passwordSettings.sync();
    }
    function clearSavedPasswords() {
        passwordSettings.savedArchives = "[]";
        passwordSettings.sync();
        if (pendingJob) pendingJob.savePassword = false;
    }
    function doRequest(kind, request, onSuccess, errorTitle, onError) {
        if (App.busy) return;
        if (request.operation !== "create" && request.archive && request.password === undefined
            && (request.operation === "read" || passwordArchiveKey(request.archive) !== passwordArchiveKey(App.archive))) {
            var saved = savedArchivePassword(request.archive);
            if (saved) request.password = saved;
        }
        pendingJob = { kind: kind, request: request, onSuccess: onSuccess, errorTitle: errorTitle, onError: onError, savePassword: false };
        App.run_job(kind, JSON.stringify(request));
    }
    function showErrorResponse(response, title) {
        var message = response && response.error ? response.error : "";
        errorDialog.openMessage(title || "", message, I18n.m("main.ok", "O"), "", false, false);
    }
    function handleJobFinished(kind, responseJson) {
        var response = {};
        try { response = JSON.parse(responseJson || "{}"); } catch (error) { response = { error: t("archive.unknown_archive_operation") }; }
        var job = pendingJob;
        pendingJob = null;
        if (response.cancelled) {
            if (job && job.onError) job.onError(response);
            return;
        }
        if (response.passwordRequired) {
            if (!job) return;
            var archivePath = job.request.archive || App.archive;
            var prompt = job.request.password
                ? fmt("main.incorrect_password_enter_the_password_for_arg1_a", [App.file_name(archivePath)])
                : fmt("main.enter_the_password_for_arg1", [App.file_name(archivePath)]);
            passwordCallback = function(password, savePassword) {
                job.request.password = password;
                job.savePassword = savePassword;
                pendingJob = job;
                App.run_job(job.kind, JSON.stringify(job.request));
            };
            passwordDialog.ask(prompt, job.savePassword);
            return;
        }
        if (response.error) {
            if (job && job.onError) job.onError(response);
            else showErrorResponse(response, job && job.errorTitle ? job.errorTitle : t("main.could_not_open_archive"));
            return;
        }
        if (job && job.savePassword && job.request.password && response.ok !== false) {
            saveArchivePassword(job.request.archive || App.archive, job.request.password);
        }
        if (job && job.onSuccess) job.onSuccess(response);
    }
    function handlePreviewsReady(payload) {
        var list = [];
        try { list = JSON.parse(payload || "[]"); } catch (error) { list = []; }
        var next = {};
        for (var key in previews) next[key] = previews[key];
        for (var i = 0; i < list.length; ++i) {
            if (!list[i].fullPath || !list[i].fileUrl) continue;
            if (isVideoName(list[i].fullPath)) {
                if (list[i].thumbnailUrl) {
                    root.setVideoThumbnailUrl(list[i].fullPath, list[i].thumbnailUrl);
                } else if (!App.video_thumbnails_native()) {
                    root.enqueueVideoThumbnail(list[i].fullPath, list[i].fileUrl);
                }
            } else {
                next[list[i].fullPath] = list[i].thumbnailUrl || list[i].fileUrl;
            }
        }
        var tried = {};
        for (var tkey in previewTried) tried[tkey] = previewTried[tkey];
        for (var j = 0; j < requestedPreviewPaths.length; ++j) tried[requestedPreviewPaths[j]] = true;
        previews = next;
        previewTried = tried;
        previewInFlight = false;
        requestedPreviewPaths = [];
        if (queuedPreviewEntries) {
            var queued = queuedPreviewEntries;
            queuedPreviewEntries = "";
            requestPreviews(queued);
        }
    }
    function requestPreviews(entriesJson) {
        if (App.busy || App.archive === "") return;
        if (previewInFlight) {
            queuedPreviewEntries = entriesJson;
            return;
        }
        previewInFlight = true;
        requestedPreviewPaths = [];
        try {
            var entries = JSON.parse(entriesJson);
            for (var i = 0; i < entries.length; ++i) {
                if (entries[i].fullPath) requestedPreviewPaths.push(entries[i].fullPath);
            }
        } catch (error) {}
        App.request_previews(entriesJson);
    }

    // ------------------------------------------------------------------
    // Archive navigation and operations
    // ------------------------------------------------------------------
    function openArchive(path, extractHere) {
        if (!path || App.busy) return;
        var absolute = App.absolute_path(path);
        doRequest("open", { operation: "read", archive: absolute }, function(response) {
            if (extractHere) {
                var destination = root.directoryOfPath(absolute);
                if (destination) root.startExtract(root.entries, destination);
            }
        }, t("main.could_not_open_archive"));
    }
    function navigate(path) {
        if (App.current_path !== path) App.change_current_path(path);
        else { currentPath = path; selectedPaths = []; }
    }
    function parentPath() {
        var path = currentPath;
        var slash = path.lastIndexOf("/");
        if (slash >= 0) navigate(path.slice(0, slash));
        else if (path.length > 0) navigate("");
    }
    function toggleTreeExpanded(path) {
        if (!path) return;
        var scrollY = archiveTable ? archiveTable.scrollPosition() : 0;
        var next = ({});
        for (var key in treeExpanded) next[key] = treeExpanded[key];
        if (next[path]) delete next[path];
        else next[path] = true;
        treeExpanded = next;
        if (archiveTable) archiveTable.restoreScrollPosition(scrollY);
    }
    function activateSelection() {
        var items = selectedItems();
        if (items.length !== 1 || App.busy) return;
        var entry = items[0];
        if (entry.isDirectory) {
            if (treeView) toggleTreeExpanded(entry.fullPath);
            else navigate(entry.fullPath);
        } else {
            stageSelection(false, items, entry);
        }
    }
    function openSelected() {
        var items = selectedItems();
        if (items.length !== 1) return;
        var row = firstSelectedRow();
        if (row) stageSelection(false, items, row.entry);
    }
    function stageSelection(forCopy, items, entry) {
        if (!items || items.length === 0 || App.busy) return;
        var kind = forCopy ? "copy" : "open-item";
        var errorTitle = forCopy ? t("main.could_not_copy_item") : t("main.could_not_open_item");
        doRequest(kind, { operation: "stage", archive: App.archive, items: items }, function(response) {
            var paths = response.paths || [];
            if (forCopy) {
                App.set_clipboard_paths(JSON.stringify(paths));
                return;
            }
            if (paths.length === 0) return;
            var file = paths[0];
            var name = entry && entry.name ? entry.name : App.file_name(file);
            var canPreview = withinPreviewSizeLimit(entry);
            if (generalSettings.useImageViewer && isImageName(name) && canPreview) {
                root.viewerStagingDir = response.stagingDirectory || "";
                imageViewer.openImage(App.file_url(file), name);
            } else if (!Qt.openUrlExternally(App.file_url(file))) {
                root.showErrorResponse({ error: t("main.the_system_could_not_open_this_file") }, t("main.could_not_open_item"));
            }
        }, errorTitle);
    }
    function copySelection() {
        var items = selectedItems();
        if (items.length > 0) stageSelection(true, items, null);
    }
    function startDragOut(paths) {
        if (!paths || paths.length === 0 || App.busy) return;
        var items = [];
        for (var i = 0; i < rows.length; ++i) {
            if (paths.indexOf(rows[i].fullPath) >= 0) items.push(rows[i].entry);
        }
        if (items.length === 0) return;
        doRequest("drag-out", { operation: "stage", archive: App.archive, items: items }, function(response) {
            var staged = response.paths || [];
            if (staged.length > 0) App.start_file_drag(JSON.stringify(staged));
        }, t("main.could_not_drag_item_out"));
    }
    function pasteFiles() {
        var paths = [];
        try { paths = JSON.parse(App.clipboard_paths() || "[]"); } catch (error) { paths = []; }
        if (!paths || paths.length === 0) {
            showErrorResponse({ error: t("main.the_clipboard_has_no_files_to_paste") }, t("main.paste_files"));
            return;
        }
        addFiles(paths);
    }
    function queryExtractAll() {
        if (App.archive === "" || entries.length === 0 || App.busy) return;
        folderDialogPurpose = "all";
        extractFolderDialog.open();
    }
    function queryExtractSelection() {
        if (selectedItems().length === 0 || App.busy) return;
        folderDialogPurpose = "selection";
        extractFolderDialog.open();
    }
    function startExtract(items, destination) {
        doRequest("extract", { operation: "extract", archive: App.archive, items: items, destination: destination },
            function(response) {}, t("main.could_not_extract_item"));
    }
    function testArchive() {
        if (App.archive === "" || App.busy) return;
        var archive = App.archive;
        testDialog.startTest(archive);
        doRequest("test", { operation: "test", archive: archive }, function(response) {
            testDialog.finishTest(response);
        }, t("main.could_not_test_archive"), function(response) {
            if (response && response.cancelled) {
                testDialog.finishTest({ cancelled: true });
            } else {
                testDialog.finishTest({
                    ok: false,
                    errors: [{
                        path: "",
                        kind: "error",
                        detail: response && response.error ? response.error : t("test.error_generic")
                    }]
                });
            }
        });
    }
    function deleteSelection() {
        var items = selectedItems();
        if (items.length === 0 || App.busy || !App.writable) return;
        deleteDialog.openMessage(t("main.delete_from_archive"),
            fmt("main.permanently_delete_the_arg1_selected_items_from", [items.length]),
            I18n.m("main.delete", "D"), I18n.m("main.cancel", "C"), true, true);
    }
    function confirmDelete() {
        var items = selectedItems();
        if (items.length === 0) return;
        doRequest("delete", { operation: "delete", archive: App.archive, items: items }, function(response) {},
            t("main.could_not_delete_items"));
    }
    function renameSelection() {
        var items = selectedItems();
        if (items.length === 0 || App.busy || !App.writable) return;
        renameTargets = items;
        renameDialog.ask(items.length > 1, items.length === 1 ? (items[0].name || "") : "");
    }
    function performRename(value) {
        var items = renameTargets;
        if (!items || items.length === 0) return;
        var multiple = items.length > 1;
        var input = String(value || "");
        var names = [];
        for (var i = 0; i < items.length; ++i) {
            var item = items[i];
            var suffix = App.file_suffix(item.name || "");
            var name = multiple && input.trim().length > 0 ? input + "-" + (i + 1) : input;
            if (multiple && name.length > 0 && !item.isDirectory && suffix.length > 0) name += "." + suffix;
            names.push(name);
        }
        doRequest("rename", { operation: "rename", archive: App.archive, items: items, names: names },
            function(response) {}, t("main.could_not_rename_items"));
    }
    function showArchiveProperties() {
        if (App.archive === "" || App.busy) return;
        propertiesDialog.openArchive(App.archive);
        doRequest("properties", { operation: "properties", archive: App.archive }, function(response) {
            propertiesDialog.finishArchive(response);
        }, t("main.could_not_read_properties"), function(response) {
            if (!propertiesDialog.loadingArchive) return;
            propertiesDialog.loadingArchive = false;
            propertiesDialog.close();
            if (!response.cancelled) root.showErrorResponse(response, t("main.could_not_read_properties"));
        });
    }
    function showSelectionProperties() {
        var items = selectedItems();
        if (items.length !== 1 || App.busy) return;
        var row = firstSelectedRow();
        propertiesDialog.openItem(items[0], row ? iconForRow(row) : "qrc:/icons/file.svg", root.entries,
            row ? themeIconForRow(row) : "text-x-generic");
    }

    // Add files with conflict plan
    function addFiles(paths) {
        if (App.busy || !App.writable || !paths || paths.length === 0) return;
        pendingAddPaths = paths.slice();
        addConfirmDialog.openMessage(t("main.add_to_archive"),
            fmt("main.add_arg1_items_to_the_current_archive_folder", [paths.length]),
            I18n.m("main.add", "A"), I18n.m("main.cancel", "C"), false, true);
    }
    function startAddPlan(paths) {
        if (!paths || paths.length === 0) return;
        var request = { operation: "plan-add", archive: App.archive, directory: currentPath, paths: paths };
        doRequest("plan-add", request, function(plan) { processAddPlan(plan, request); }, t("main.could_not_add_files"));
    }
    function createAdditionPlan(archiveEntries) {
        var state = { effective: {}, accepted: {}, replacements: {}, skippedPath: "", skippedGroup: null };
        var source = Array.isArray(archiveEntries) ? archiveEntries : [];
        for (var i = 0; i < source.length; ++i) {
            var item = source[i];
            if (!item) continue;
            var path = item.fullPath || "";
            state.effective[path] = item;
            while (path.indexOf("/") >= 0) {
                path = path.slice(0, path.lastIndexOf("/"));
                if (state.effective[path]) break;
                state.effective[path] = {
                    fullPath: path,
                    storedPath: path,
                    name: path.slice(path.lastIndexOf("/") + 1),
                    isDirectory: true
                };
            }
        }
        return state;
    }
    function additionIsSkipped(state, item) {
        return state.skippedPath !== "" && item.group === state.skippedGroup
            && String(item.fullPath || "").indexOf(state.skippedPath + "/") === 0;
    }
    function additionConflict(state, item) {
        var existing = state.effective[item.fullPath];
        if (item.isDirectory && existing && existing.isDirectory) return null;
        return existing || null;
    }
    function eraseDescendants(map, path) {
        var prefix = path + "/";
        for (var key in map) {
            if (key.indexOf(prefix) === 0) delete map[key];
        }
    }
    function additionApply(state, item, skip) {
        var path = item.fullPath;
        if (skip) {
            if (item.isDirectory) {
                state.skippedPath = path;
                state.skippedGroup = item.group;
            }
            return;
        }
        var existing = state.effective[path];
        if (item.isDirectory && existing && existing.isDirectory) return;
        if (existing && existing.source === undefined) state.replacements[path] = existing;
        if (existing && existing.isDirectory) {
            eraseDescendants(state.effective, path);
            eraseDescendants(state.accepted, path);
        }
        state.effective[path] = item;
        state.accepted[path] = item;
    }
    function processAddPlan(plan, baseRequest) {
        var state = createAdditionPlan(plan.entries || []);
        var candidates = plan.candidates || [];
        var approvals = {};
        var repeat = "";
        var index = 0;
        function finish() {
            var request = JSON.parse(JSON.stringify(baseRequest));
            request.operation = "add";
            request.approvals = approvals;
            doRequest("add", request, function(response) {}, t("main.could_not_add_files"));
        }
        function next() {
            while (index < candidates.length) {
                var incoming = candidates[index++];
                if (additionIsSkipped(state, incoming)) continue;
                var existing = additionConflict(state, incoming);
                if (!existing) {
                    additionApply(state, incoming, false);
                    continue;
                }
                var decision = repeat;
                if (!decision) {
                    conflictDialog.openWith(existing, incoming, candidates.length > 1, function(choice, applyRemaining) {
                        if (!choice) return;
                        if (applyRemaining) repeat = choice;
                        approvals[incoming.id] = { action: choice, existing: existing, incoming: incoming };
                        additionApply(state, incoming, choice === "skip");
                        next();
                    });
                    return;
                }
                approvals[incoming.id] = { action: decision, existing: existing, incoming: incoming };
                additionApply(state, incoming, decision === "skip");
            }
            finish();
        }
        next();
    }

    // Column and sorting handlers
    function toggleColumn(key, visible) {
        if (key === "name") return;
        var next = [];
        for (var i = 0; i < allColumnKeys.length; ++i) {
            var candidate = allColumnKeys[i];
            if (candidate === "name" || visibleColumns.indexOf(candidate) >= 0 || (candidate === key && visible)) next.push(candidate);
        }
        if (!visible) next = next.filter(function(item) { return item !== key; });
        visibleColumns = next;
        uiSettings.visibleColumns = visibleColumns.join(",");
    }
    function requestSort(key) {
        if (sortKey === key) sortAscending = !sortAscending;
        else { sortKey = key; sortAscending = true; }
        uiSettings.sortKey = sortKey;
        uiSettings.sortAscending = sortAscending;
    }
    function updateColumnWidths(widths) {
        columnWidths = widths;
        uiSettings.columnWidths = JSON.stringify(widths);
    }

    // ------------------------------------------------------------------
    // Actions and menus
    // ------------------------------------------------------------------
    Action {
        id: openArchiveAction
        text: I18n.m("main.open_archive_ellipsis", "O")
        icon.name: I18n.themeIcon("document-open")
        icon.source: "qrc:/icons/open.svg"
        icon.color: palette.buttonText
        shortcut: StandardKey.Open
        enabled: !App.busy
        onTriggered: openArchiveDialog.open()
    }
    Action {
        id: newArchiveAction
        text: I18n.m("main.new_archive", "N")
        icon.name: I18n.themeIcon("document-new")
        icon.source: "qrc:/icons/new.svg"
        icon.color: palette.buttonText
        shortcut: StandardKey.New
        enabled: !App.busy
        onTriggered: createWizard.openWizard()
    }
    Action {
        id: extractAllAction
        text: I18n.m("main.extract_ellipsis_2", "E")
        icon.name: I18n.themeIcon("archive-extract")
        icon.source: "qrc:/icons/extract.svg"
        icon.color: palette.buttonText
        enabled: App.archive !== "" && !App.busy
        onTriggered: root.queryExtractAll()
    }
    Action {
        id: testArchiveAction
        text: I18n.m("main.test_archive", "T")
        icon.name: I18n.themeIcon("dialog-ok-apply")
        icon.source: "qrc:/icons/test.svg"
        icon.color: palette.buttonText
        enabled: App.archive !== "" && !App.busy
        onTriggered: root.testArchive()
    }
    Action {
        id: pasteAction
        text: I18n.m("main.paste_files", "F")
        icon.name: I18n.themeIcon("edit-paste")
        icon.source: "qrc:/icons/paste.svg"
        icon.color: palette.buttonText
        shortcut: StandardKey.Paste
        enabled: App.archive !== "" && App.writable && !App.busy
        onTriggered: root.pasteFiles()
    }
    Action {
        id: archivePropertiesAction
        text: I18n.m("main.properties", "P")
        icon.name: I18n.themeIcon("document-properties")
        icon.source: "qrc:/icons/properties.svg"
        icon.color: palette.buttonText
        enabled: App.archive !== "" && !App.busy
        onTriggered: root.showArchiveProperties()
    }
    Action {
        id: quitAction
        text: I18n.m("main.quit", "Q")
        icon.name: I18n.themeIcon("application-exit")
        icon.source: "qrc:/icons/quit.svg"
        icon.color: palette.buttonText
        shortcut: StandardKey.Quit
        onTriggered: root.close()
    }
    Action {
        id: benchmarkAction
        text: I18n.m("bench.configure", "C")
        icon.name: I18n.themeIcon("battery-profile-performance")
        icon.source: "qrc:/icons/test.svg"
        icon.color: palette.buttonText
        enabled: !App.busy
        onTriggered: benchmarkDialog.open()
    }
    Action {
        id: settingsAction
        text: I18n.m("main.settings_ellipsis", "S")
        icon.name: I18n.themeIcon("settings-configure")
        icon.source: "qrc:/icons/settings.svg"
        icon.color: palette.buttonText
        enabled: !App.busy
        onTriggered: root.openSettings()
    }
    Action {
        id: aboutAction
        text: I18n.m("main.about_rainfall_antares", "A")
        icon.name: I18n.themeIcon("help-about")
        icon.source: "qrc:/icons/app.svg"
        icon.color: palette.buttonText
        onTriggered: aboutDialog.open()
    }
    Action {
        id: openSelectedAction
        text: I18n.m("main.open", "O")
        icon.name: I18n.themeIcon("document-open")
        icon.source: "qrc:/icons/open.svg"
        icon.color: palette.buttonText
        enabled: root.selectedPaths.length === 1 && !App.busy
        onTriggered: root.activateSelection()
    }
    Action {
        id: copyFileAction
        text: I18n.m("main.copy_file", "C")
        icon.name: I18n.themeIcon("edit-copy")
        icon.source: "qrc:/icons/copy.svg"
        icon.color: palette.buttonText
        shortcut: StandardKey.Copy
        enabled: root.selectedPaths.length > 0 && !App.busy
        onTriggered: root.copySelection()
    }
    Action {
        id: extractSelectionAction
        text: I18n.m("main.extract_ellipsis_2", "E")
        icon.name: I18n.themeIcon("archive-extract")
        icon.source: "qrc:/icons/extract.svg"
        icon.color: palette.buttonText
        enabled: root.selectedPaths.length > 0 && !App.busy
        onTriggered: root.queryExtractSelection()
    }
    Action {
        id: renameAction
        text: I18n.m("main.rename_ellipsis", "R")
        icon.name: I18n.themeIcon("edit-rename")
        icon.source: "qrc:/icons/rename.svg"
        icon.color: palette.buttonText
        shortcut: "F2"
        enabled: root.selectedPaths.length > 0 && App.writable && !App.busy
        onTriggered: root.renameSelection()
    }
    Action {
        id: deleteAction
        text: I18n.m("main.remove_selected_items", "S")
        icon.name: I18n.themeIcon("edit-delete")
        icon.source: "qrc:/icons/delete.svg"
        icon.color: palette.buttonText
        shortcut: StandardKey.Delete
        enabled: root.selectedPaths.length > 0 && App.writable && !App.busy
        onTriggered: root.deleteSelection()
    }
    Action {
        id: selectionPropertiesAction
        text: I18n.m("main.properties", "P")
        icon.name: I18n.themeIcon("document-properties")
        icon.source: "qrc:/icons/properties.svg"
        icon.color: palette.buttonText
        enabled: root.selectedPaths.length === 1 && !App.busy
        onTriggered: root.showSelectionProperties()
    }

    menuBar: MenuBar {
        Menu {
            title: I18n.m("main.file", "F")
            MenuItem { action: openArchiveAction }
            MenuItem { action: newArchiveAction }
            MenuSeparator {}
            MenuItem { action: extractAllAction }
            MenuItem { action: testArchiveAction }
            MenuItem { action: pasteAction }
            MenuSeparator {}
            MenuItem { action: archivePropertiesAction }
            MenuSeparator {}
            MenuItem { action: quitAction }
        }
        Menu {
            title: I18n.m("bench.title", "B")
            MenuItem { action: benchmarkAction }
        }
        Menu {
            title: I18n.m("main.more", "M")
            MenuItem { action: settingsAction }
            MenuItem { action: aboutAction }
        }
    }

    // ------------------------------------------------------------------
    // Main content
    // ------------------------------------------------------------------
    ColumnLayout {
        anchors.fill: parent
        spacing: 0

        ToolBar {
            Layout.fillWidth: true
            visible: App.archive !== ""
            RowLayout {
                anchors.fill: parent
                spacing: 2
                ToolButton {
                    text: I18n.m("main.extract_ellipsis_2", "E")
                    icon.name: I18n.themeIcon("archive-extract")
                    icon.source: "qrc:/icons/extract.svg"
                    icon.color: palette.buttonText
                    display: AbstractButton.TextBesideIcon
                    enabled: App.archive !== "" && !App.busy
                    onClicked: root.queryExtractAll()
                }
                ToolButton {
                    text: I18n.m("wizard.add_files_ellipsis", "A")
                    icon.name: I18n.themeIcon("archive-insert")
                    icon.source: "qrc:/icons/add.svg"
                    icon.color: palette.buttonText
                    display: AbstractButton.TextBesideIcon
                    enabled: App.writable && !App.busy
                    onClicked: addFilesDialog.open()
                }
                ToolButton {
                    text: I18n.m("main.open_selected_item", "O")
                    icon.name: I18n.themeIcon("document-open")
                    icon.source: "qrc:/icons/open.svg"
                    icon.color: palette.buttonText
                    display: AbstractButton.TextBesideIcon
                    enabled: root.selectedPaths.length === 1 && !App.busy
                    onClicked: root.openSelected()
                }
                ToolButton {
                    text: I18n.m("main.remove_selected_items", "S")
                    icon.name: I18n.themeIcon("edit-delete")
                    icon.source: "qrc:/icons/delete.svg"
                    icon.color: palette.buttonText
                    display: AbstractButton.TextBesideIcon
                    enabled: root.selectedPaths.length > 0 && App.writable && !App.busy
                    onClicked: root.deleteSelection()
                }
                Item { Layout.fillWidth: true }
                ToolButton {
                    visible: root.treeView
                    text: I18n.m("main.search", "S")
                    icon.name: I18n.themeIcon("edit-find")
                    icon.source: "qrc:/icons/search.svg"
                    icon.color: palette.buttonText
                    display: AbstractButton.TextBesideIcon
                    onClicked: root.toggleTreeSearch()
                }
            }
        }

        StackLayout {
            Layout.fillWidth: true
            Layout.fillHeight: true
            currentIndex: App.archive === "" ? 0 : 1

            // Home page
            Item {
                ColumnLayout {
                    anchors.centerIn: parent
                    spacing: 14
                    Image {
                        Layout.alignment: Qt.AlignHCenter
                        source: "qrc:/icons/app.svg"
                        sourceSize.width: 84
                        sourceSize.height: 84
                        Layout.preferredWidth: 84
                        Layout.preferredHeight: 84
                        fillMode: Image.PreserveAspectFit
                    }
                    Label {
                        Layout.alignment: Qt.AlignHCenter
                        text: "Rainfall Antares"
                        font.pointSize: 15
                        font.bold: true
                    }
                    Button {
                        Layout.alignment: Qt.AlignHCenter
                        Layout.preferredWidth: 230
                        text: I18n.m("main.open_archive_2", "O")
                        icon.name: I18n.themeIcon("document-open")
                        icon.source: "qrc:/icons/open.svg"
                        icon.color: palette.buttonText
                        highlighted: true
                        enabled: !App.busy
                        onClicked: openArchiveDialog.open()
                    }
                    Button {
                        Layout.alignment: Qt.AlignHCenter
                        Layout.preferredWidth: 230
                        text: I18n.m("main.new_archive", "N")
                        icon.name: I18n.themeIcon("document-new")
                        icon.source: "qrc:/icons/new.svg"
                        icon.color: palette.buttonText
                        enabled: !App.busy
                        onClicked: createWizard.openWizard()
                    }
                    Button {
                        Layout.alignment: Qt.AlignHCenter
                        Layout.preferredWidth: 230
                        text: I18n.m("main.about", "A")
                        icon.name: I18n.themeIcon("help-about")
                        icon.source: "qrc:/icons/info.svg"
                        icon.color: palette.buttonText
                        onClicked: aboutDialog.open()
                    }
                }
            }

            // Archive browser
            ColumnLayout {
                spacing: 4
                anchors.margins: 6
                Layout.fillWidth: true
                Layout.fillHeight: true

                RowLayout {
                    visible: !root.treeView || root.treeSearchVisible
                    Layout.fillWidth: true
                    Layout.leftMargin: 6
                    Layout.rightMargin: 6
                    Layout.topMargin: 6
                    spacing: 4

                    ToolButton {
                        visible: !root.treeView
                        icon.name: I18n.themeIcon("go-previous")
                        icon.source: "qrc:/icons/back.svg"
                        icon.color: palette.buttonText
                        ToolTip.visible: hovered
                        ToolTip.text: I18n.t("main.go_up")
                        enabled: root.currentPath.length > 0 && !App.busy
                        onClicked: root.parentPath()
                    }
                    Flickable {
                        visible: !root.treeView
                        Layout.fillWidth: true
                        Layout.preferredHeight: 30
                        clip: true
                        contentWidth: crumbsRow.width
                        contentHeight: 30
                        interactive: contentWidth > width
                        flickableDirection: Flickable.HorizontalFlick
                        boundsBehavior: Flickable.StopAtBounds

                        Row {
                            id: crumbsRow
                            height: 30
                            spacing: 1
                            Repeater {
                                model: root.displayedCrumbs
                                delegate: Item {
                                    required property var modelData
                                    width: modelData.ellipsis ? moreButton.width : crumbButton.width
                                    height: 30
                                    ToolButton {
                                        id: crumbButton
                                        visible: !modelData.ellipsis
                                        height: 30
                                        text: modelData.ellipsis ? "" : modelData.name
                                        ToolTip.visible: hovered
                                        ToolTip.text: modelData.path || modelData.name
                                        font.pointSize: 9
                                        padding: 6
                                        enabled: !modelData.current
                                        onClicked: root.navigate(modelData.path)
                                    }
                                    ToolButton {
                                        id: moreButton
                                        visible: modelData.ellipsis === true
                                        height: 30
                                        text: "…"
                                        ToolTip.visible: hovered
                                        ToolTip.text: I18n.t("main.more_parent_folders")
                                        Menu {
                                            id: hiddenPathMenu
                                            Repeater {
                                                model: modelData.hidden || []
                                                delegate: MenuItem {
                                                    required property var modelData
                                                    text: modelData.path
                                                    onTriggered: root.navigate(modelData.path)
                                                }
                                            }
                                        }
                                        onClicked: hiddenPathMenu.popup()
                                    }
                                }
                            }
                        }
                    }
                    Item {
                        visible: root.treeView
                        Layout.fillWidth: true
                    }
                    TextField {
                        id: searchField
                        Layout.preferredWidth: 220
                        Layout.maximumWidth: 240
                        placeholderText: I18n.t("main.search_current_folder")
                        selectByMouse: true
                        onTextChanged: {
                            if (root.entries.length < 2000) root.searchText = text;
                            else searchTimer.restart();
                        }
                    }
                    Timer {
                        id: searchTimer
                        interval: 120
                        repeat: false
                        onTriggered: root.searchText = searchField.text
                    }
                }

                RowLayout {
                    Layout.fillWidth: true
                    Layout.fillHeight: true
                    Layout.leftMargin: 6
                    Layout.rightMargin: 6
                    Layout.bottomMargin: 6
                    spacing: 6

                    ArchiveTable {
                        id: archiveTable
                        Layout.fillWidth: true
                        Layout.fillHeight: true
                        tableScale: root.tableScale
                        rows: root.rows
                        columnKeys: root.visibleColumns
                        savedWidths: root.columnWidths
                        previews: root.previews
                        videoThumbnails: root.videoThumbnails
                        shellIcons: root.shellIcons
                        previewTried: root.previewTried
                        previewSizeLimitBytes: root.previewSizeLimitBytes
                        previewVideos: behaviorSettings.previewVideos
                        selectedPaths: root.selectedPaths
                        sortKey: root.sortKey
                        sortAscending: root.sortAscending
                        treeMode: root.treeView
                        onTreeExpandRequested: function(path) { root.toggleTreeExpanded(path); }
                        onSelectionChanged: function(paths) { root.selectedPaths = paths; }
                        onSortRequested: function(key) { root.requestSort(key); }
                        onColumnVisibilityToggled: function(key, visible) { root.toggleColumn(key, visible); }
                        onColumnWidthsChanged: function(widths) { root.updateColumnWidths(widths); }
                        onActivateRequested: root.activateSelection()
                        onContextMenuRequested: function(x, y, path) { rowMenu.popup() }
                        onPreviewsRequested: function(entriesJson) { root.requestPreviews(entriesJson); }
                        onShellIconsRequested: function(entriesJson) { root.requestShellIcons(entriesJson); }
                        onDragOutRequested: function(paths) { root.startDragOut(paths); }
                    }

                    Rectangle {
                        visible: root.showInformationPanel
                        Layout.preferredWidth: 230
                        Layout.minimumWidth: 190
                        Layout.maximumWidth: 280
                        Layout.fillHeight: true
                        color: palette.window
                        border.color: palette.mid
                        border.width: 1

                        ColumnLayout {
                            anchors.fill: parent
                            anchors.margins: 12
                            spacing: 10
                            Item {
                                Layout.alignment: Qt.AlignHCenter
                                Layout.preferredWidth: 64
                                Layout.preferredHeight: 64
                                AppIcon {
                                    anchors.fill: parent
                                    themeIcon: root.currentSelectedRow
                                        ? root.themeIconForRow(root.currentSelectedRow, root.previews, root.videoThumbnails) : ""
                                    source: {
                                        if (root.currentSelectedRow) return root.iconForRow(root.currentSelectedRow, root.previews, root.videoThumbnails);
                                        return "qrc:/icons/app.svg";
                                    }
                                    sourceSize.width: 64
                                    sourceSize.height: 64
                                    fillMode: Image.PreserveAspectFit
                                }
                                AppIcon {
                                    visible: !!root.currentSelectedRow && root.currentSelectedRow.isVideo === true
                                    anchors.right: parent.right
                                    anchors.bottom: parent.bottom
                                    width: 26
                                    height: 26
                                    themeIcon: "video-x-generic"
                                    source: "qrc:/icons/video.svg"
                                    sourceSize.width: 48
                                    sourceSize.height: 48
                                }
                            }
                            Label {
                                Layout.fillWidth: true
                                horizontalAlignment: Text.AlignHCenter
                                text: root.currentSelectedRow ? root.currentSelectedRow.name : App.file_name(App.archive)
                                wrapMode: Text.Wrap
                                font.bold: true
                            }
                            Label {
                                Layout.fillWidth: true
                                horizontalAlignment: Text.AlignHCenter
                                text: root.currentSelectedRow && !root.currentSelectedRow.isDir
                                    ? root.formatBytes(root.currentSelectedRow.entry.size || 0) : ""
                                visible: text.length > 0
                            }
                            Label {
                                Layout.fillWidth: true
                                horizontalAlignment: Text.AlignHCenter
                                text: root.currentSelectedRow ? root.fileTypeText(root.currentSelectedRow.entry) : ""
                                visible: text.length > 0
                                color: palette.placeholderText
                            }
                            Item { Layout.fillHeight: true }
                        }
                    }
                }
            }
        }
    }

    // ------------------------------------------------------------------
    // Context menu
    // ------------------------------------------------------------------
    Menu {
        id: rowMenu
        MenuItem { action: openSelectedAction }
        MenuItem { action: copyFileAction }
        MenuItem { action: extractSelectionAction }
        MenuItem { action: testArchiveAction }
        MenuSeparator {}
        MenuItem { action: renameAction }
        MenuItem { action: deleteAction }
        MenuSeparator {}
        MenuItem { action: selectionPropertiesAction }
        MenuSeparator {}
        MenuItem { action: pasteAction }
    }

    // ------------------------------------------------------------------
    // Dialogs and file pickers
    // ------------------------------------------------------------------
    FileDialog {
        id: openArchiveDialog
        fileMode: FileDialog.OpenFile
        title: I18n.t("main.open_archive")
        nameFilters: [I18n.t("main.all_files")]
        onAccepted: root.openArchive(root.urlToPath(selectedFile))
    }
    FileDialog {
        id: addFilesDialog
        fileMode: FileDialog.OpenFiles
        title: I18n.t("wizard.add_files_ellipsis")
        onAccepted: root.addFiles(selectedFiles.map(root.urlToPath))
    }
    FolderDialog {
        id: addFolderDialog
        title: I18n.t("wizard.add_folder_ellipsis")
        onAccepted: root.addFiles([root.urlToPath(selectedFolder)])
    }
    FolderDialog {
        id: extractFolderDialog
        title: I18n.t("main.choose_extraction_location")
        onAccepted: {
            var destination = root.urlToPath(selectedFolder);
            if (root.folderDialogPurpose === "selection") root.startExtract(root.selectedItems(), destination);
            else root.startExtract(root.entries, destination);
        }
    }

    ConfirmDialog {
        id: errorDialog
    }
    ConfirmDialog {
        id: deleteDialog
        onConfirmed: root.confirmDelete()
    }
    ConfirmDialog {
        id: addConfirmDialog
        onConfirmed: root.startAddPlan(root.pendingAddPaths)
    }
    PasswordDialog {
        id: passwordDialog
        onPasswordEntered: function(password, savePassword) {
            var callback = root.passwordCallback;
            root.passwordCallback = null;
            if (callback) callback(password, savePassword);
        }
        onClosed: {
            root.passwordCallback = null;
            Qt.callLater(function() {
                if (testDialog.running && !App.busy && root.pendingJob === null)
                    testDialog.finishTest({ cancelled: true });
            });
        }
    }
    RenameDialog {
        id: renameDialog
        onRenameEntered: function(value) { root.performRename(value); }
    }
    ConflictDialog {
        id: conflictDialog
    }
    PropertiesDialog {
        id: propertiesDialog
    }
    ImageViewerDialog {
        id: imageViewer
        onClosed: {
            if (root.viewerStagingDir) {
                App.remove_directory(root.viewerStagingDir);
                root.viewerStagingDir = "";
            }
        }
    }
    Loader {
        id: videoThumbnailLoader
        active: false
        x: 0
        y: 0
        z: -100
        sourceComponent: videoThumbnailComponent
        onLoaded: {
            if (!item) return;
            var pending = root.videoThumbnailQueue;
            root.videoThumbnailQueue = [];
            for (var i = 0; i < pending.length; ++i) item.enqueue(pending[i]);
        }
    }
    Component {
        id: videoThumbnailComponent
        VideoThumbnailGenerator {
            onThumbnailReady: function(fullPath, thumbnailPath) {
                root.setVideoThumbnail(fullPath, thumbnailPath);
            }
            onThumbnailFailed: function(fullPath) {
                // Keep the regular file icon and video badge when a codec fails.
            }
        }
    }
    AboutDialog {
        id: aboutDialog
    }
    ArchiveTestDialog {
        id: testDialog
    }
    BenchmarkDialog {
        id: benchmarkDialog
        backends: root.allBackends.filter(function(id) { return id !== "appimage" && id !== "antares" && id !== "isomage" && id !== "rar-rs"; })
        names: settingsDialog.backendNames
        onRequested: function(request) {
            root.doRequest("benchmark", request, function(response) {
                benchmarkDialog.rows = response.rows;
            }, I18n.t("bench.title"));
        }
    }
    SettingsDialog {
        id: settingsDialog
        tableScale: root.tableScale
        savedPasswords: root.savedPasswords
        onClearSavedPasswords: root.clearSavedPasswords()
        onAcceptedSettings: function(language, showInfo, allowCrc, trailingSlash, scale, order, disabled, previewLimit, previewLimitMb, previewVideos, viewModeValue, progressDetailsValue, foldersFirstValue, mergeChainsValue) {
            root.applySettings(language, showInfo, allowCrc, trailingSlash, scale, order, disabled, previewLimit, previewLimitMb, previewVideos, viewModeValue, progressDetailsValue, foldersFirstValue, mergeChainsValue);
        }
    }
    Loader {
        id: progressLoader
        active: App.progress_active
        sourceComponent: progressComponent
    }
    Component {
        id: progressComponent
        ProgressDialog { showDetails: root.showProgressDetails }
    }
    CreateWizard {
        id: createWizard
        onCreateRequested: function(request) {
            root.doRequest("create", request, function(response) {}, I18n.t("main.could_not_create_archive"));
        }
    }

    // ------------------------------------------------------------------
    // Keyboard shortcuts and file drop target
    // ------------------------------------------------------------------
    Shortcut { sequences: [StandardKey.Find]; enabled: App.archive !== ""; onActivated: root.focusSearch() }
    Shortcut { sequences: [StandardKey.Refresh]; enabled: false; onActivated: {} }
    Shortcut { sequence: "Backspace"; enabled: App.archive !== "" && root.currentPath.length > 0 && !App.busy; onActivated: root.parentPath() }

    DropArea {
        anchors.fill: parent
        onEntered: function(drag) {
            if (drag.hasUrls) drag.acceptProposedAction();
        }
        onDropped: function(drop) {
            if (!drop.hasUrls) return;
            var paths = [];
            for (var i = 0; i < drop.urls.length; ++i) {
                var path = root.urlToPath(drop.urls[i]);
                if (path) paths.push(path);
            }
            if (paths.length === 0) return;
            drop.acceptProposedAction();
            if (App.archive === "") root.openArchive(paths[0]);
            else if (App.writable) root.addFiles(paths);
        }
    }
}
