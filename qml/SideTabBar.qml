import QtQuick
import QtQuick.Controls
import QtQuick.Layouts

Rectangle {
    id: root
    property var model: []
    property int currentIndex: 0
    signal activated(int index)

    implicitWidth: 132
    color: palette.alternateBase
    border.color: palette.mid
    border.width: 1
    radius: 3

    ColumnLayout {
        anchors.fill: parent
        anchors.margins: 4
        spacing: 2

        Repeater {
            model: root.model
            delegate: ItemDelegate {
                id: delegate
                required property string modelData
                required property int index
                Layout.fillWidth: true
                text: modelData
                highlighted: root.currentIndex === index
                hoverEnabled: true
                onClicked: {
                    root.currentIndex = index;
                    root.activated(index);
                }
                contentItem: Text {
                    text: delegate.text
                    font: delegate.font
                    color: delegate.highlighted ? delegate.palette.highlightedText : delegate.palette.text
                    verticalAlignment: Text.AlignVCenter
                    elide: Text.ElideRight
                }
                background: Rectangle {
                    radius: 3
                    color: delegate.highlighted
                        ? delegate.palette.highlight
                        : (delegate.hovered ? delegate.palette.mid : "transparent")
                    opacity: delegate.highlighted ? 0.9 : (delegate.hovered ? 0.55 : 0)
                }
            }
        }
        Item { Layout.fillHeight: true }
    }
}
