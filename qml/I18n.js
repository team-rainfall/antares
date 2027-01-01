
// Translations use stable localization keys from the compiled .ts catalogs.
// Reading App.language_revision makes every QML binding that calls t()
// re-evaluate when the user changes the interface language.
function t(key) {
    App.language_revision;
    return App.tr(key);
}

function fmt(key, args) {
    var text = t(key);
    for (var i = 0; i < args.length; ++i) {
        var value = args[i];
        text = text.replace(new RegExp("%" + (i + 1), "g"), value === undefined || value === null ? "" : String(value));
    }
    return text;
}

function usesCjkMnemonics() {
    var language = (typeof App !== "undefined" && App.language) ? String(App.language) : "";
    return language.indexOf("zh") === 0;
}

function decorateMnemonic(text, letter) {
    var value = String(text || "");
    var key = String(letter || "");
    if (!key) return value;
    if (usesCjkMnemonics()) {
        var suffix = "(&" + key.toUpperCase() + ")";
        var ellipsis = "";
        if (value.slice(-1) === "…") {
            value = value.slice(0, -1);
            ellipsis = "…";
        } else if (value.slice(-3) === "...") {
            value = value.slice(0, -3);
            ellipsis = "...";
        }
        return value + suffix + ellipsis;
    }
    var lower = value.toLowerCase();
    var target = key.toLowerCase();
    var index = -1;
    for (var i = 0; i < value.length; ++i) {
        if (lower.charAt(i) !== target) continue;
        if (i === 0 || /[\s\(\[]/.test(value.charAt(i - 1))) {
            index = i;
            break;
        }
    }
    if (index < 0) index = lower.indexOf(target);
    if (index >= 0) return value.slice(0, index) + "&" + value.slice(index);
    return value + "(&" + key.toUpperCase() + ")";
}

// Localized label with an Ark-style keyboard mnemonic. Unicode translations
// append the standard "(&X)" marker, while Latin text marks the matching word.
function m(key, letter) {
    return decorateMnemonic(t(key), letter);
}

// Prefer the platform icon theme on Linux and keep bundled icons everywhere else.
function themeIcon(name) {
    return Qt.platform.os === "linux" ? name : "";
}
