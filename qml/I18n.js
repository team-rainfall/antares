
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
