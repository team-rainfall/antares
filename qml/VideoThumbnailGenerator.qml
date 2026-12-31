import QtQuick
import QtMultimedia

Item {
    id: generator
    width: 160
    height: 90
    visible: true

    property var queue: []
    property var current: null
    property bool busy: false
    property bool playStarted: false
    property bool captureStarted: false

    signal thumbnailReady(string fullPath, string thumbnailPath)
    signal thumbnailFailed(string fullPath)

    function enqueue(item) {
        if (!item || !item.fullPath || !item.fileUrl || !item.thumbnailPath) return;
        if (busy && current && current.fullPath === item.fullPath) return;
        for (var i = 0; i < queue.length; ++i) {
            if (queue[i].fullPath === item.fullPath) return;
        }
        queue.push(item);
        processNext();
    }
    function clear() {
        queue = [];
        captureTimer.stop();
        loadTimer.stop();
        player.stop();
        player.source = "";
        current = null;
        busy = false;
        playStarted = false;
        captureStarted = false;
    }
    function processNext() {
        if (busy || queue.length === 0) return;
        var item = queue.shift();
        current = item;
        busy = true;
        playStarted = false;
        captureStarted = false;
        player.stop();
        player.source = item.fileUrl;
        loadTimer.restart();
    }
    function startCapture() {
        if (!busy || !current || captureStarted) return;
        captureStarted = true;
        captureTimer.stop();
        loadTimer.stop();
        player.pause();
        var item = current;
        output.grabToImage(function(result) {
            if (!busy || current !== item) return;
            var saved = result && result.saveToFile(item.thumbnailPath);
            finish(item, saved === true);
        }, Qt.size(160, 90));
    }
    function finish(item, ok) {
        captureTimer.stop();
        loadTimer.stop();
        player.stop();
        player.source = "";
        current = null;
        busy = false;
        playStarted = false;
        captureStarted = false;
        if (item) {
            if (ok) thumbnailReady(item.fullPath, item.thumbnailPath);
            else thumbnailFailed(item.fullPath);
        }
        Qt.callLater(processNext);
    }

    VideoOutput {
        id: output
        anchors.fill: parent
        fillMode: VideoOutput.PreserveAspectFit
    }
    MediaPlayer {
        id: player
        videoOutput: output
        autoPlay: false
        onMediaStatusChanged: {
            if (!generator.busy) return;
            if (mediaStatus === MediaPlayer.LoadedMedia || mediaStatus === MediaPlayer.BufferedMedia) {
                if (!generator.playStarted) {
                    generator.playStarted = true;
                    if (duration > 2500) player.position = 1000;
                    player.play();
                    captureTimer.restart();
                }
            } else if (mediaStatus === MediaPlayer.EndOfMedia) {
                generator.startCapture();
            } else if (mediaStatus === MediaPlayer.InvalidMedia) {
                generator.finish(generator.current, false);
            }
        }
        onErrorOccurred: function(error, message) {
            if (generator.busy && error !== MediaPlayer.NoError) {
                generator.finish(generator.current, false);
            }
        }
    }
    Timer {
        id: captureTimer
        interval: 550
        repeat: false
        onTriggered: generator.startCapture()
    }
    Timer {
        id: loadTimer
        interval: 5000
        repeat: false
        onTriggered: {
            if (generator.busy) generator.finish(generator.current, false);
        }
    }
}
