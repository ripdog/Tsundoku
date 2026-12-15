import QtQuick
import org.kde.kirigami as Kirigami

/// Makes a wheel notch scroll as many lines of `flickable` as the system is set to.
///
/// Scroll views take a line to be 20 pixels high, whatever they show. This goes by
/// the height of the lines that are there: rows in a list, or lines of text.
Kirigami.WheelHandler {
    id: root

    /// What to scroll.
    required property Flickable flickable
    /// The height of a line; by default, of a row in a list whose rows are all alike.
    /// While it is 0 (an empty list), the usual step applies.
    property real lineHeight: flickable.currentItem ? flickable.currentItem.height + flickable.spacing : 0

    verticalStepSize: lineHeight * Qt.styleHints.wheelScrollLines

    /// The scroll view around `flickable` has a handler of its own, and the last one
    /// attached gets the wheel first, so this attaches after being put in the view.
    function attach() {
        target = null
        target = flickable
    }
    Component.onCompleted: Qt.callLater(attach)
    readonly property Connections watcher: Connections {
        target: root.flickable
        function onParentChanged() { Qt.callLater(root.attach) }
    }
}
