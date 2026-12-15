import QtQuick
import org.kde.kirigami as Kirigami

/// Middle-click scrolling, as in web browsers. Covers a Flickable and leaves
/// everything but the middle button to what is under it.
///
/// A middle click starts scrolling until the next click; pressing and dragging
/// scrolls until the button is released. The further the pointer is from where
/// it started, the faster it goes.
MouseArea {
    id: root

    /// What to scroll.
    required property Flickable flickable
    /// Whether it is scrolling now.
    readonly property bool active: internal.active

    /// The content should move by this many pixels.
    signal scrolled(real delta)
    signal started()
    /// The wheel was turned over the Flickable, which handles it itself.
    signal wheelTurned()

    function stop() {
        internal.active = false
    }

    parent: flickable
    anchors.fill: parent
    z: 1
    acceptedButtons: active ? Qt.AllButtons : Qt.MiddleButton
    hoverEnabled: active
    preventStealing: true
    // Without a shape of its own, the text below keeps its cursor.
    cursorShape: active ? Qt.SizeVerCursor : undefined

    onPressed: mouse => {
        if (active) {
            stop()
            return
        }
        if (flickable.contentHeight <= flickable.height) {
            mouse.accepted = false
            return
        }
        internal.startX = mouse.x
        internal.startY = mouse.y
        internal.dragged = false
        internal.active = true
        started()
    }
    onPositionChanged: {
        if (pressed && internal.speed !== 0)
            internal.dragged = true
    }
    onReleased: {
        if (internal.dragged)
            stop()
    }
    onCanceled: stop()
    onVisibleChanged: stop()
    onWheel: wheel => {
        stop()
        wheelTurned()
        wheel.accepted = false
    }

    Window.onActiveChanged: stop()

    QtObject {
        id: internal
        property bool active: false
        property bool dragged: false
        property real startX: 0
        property real startY: 0

        readonly property real deadZone: marker.width / 2
        /// Pixels per second: slow enough to read by near the start, quickly
        /// faster further out.
        readonly property real speed: {
            const offset = root.mouseY - startY
            const distance = Math.max(0, Math.abs(offset) - deadZone)
            return Math.sign(offset) * (distance * 3 + distance * distance * 0.04)
        }
    }

    FrameAnimation {
        running: root.active && internal.speed !== 0
        // A stalled frame must not turn into a jump.
        onTriggered: root.scrolled(internal.speed * Math.min(frameTime, 0.1))
    }

    Rectangle {
        id: marker
        visible: root.active
        x: internal.startX - width / 2
        y: internal.startY - height / 2
        width: Kirigami.Units.iconSizes.medium
        height: width
        radius: width / 2
        color: Kirigami.Theme.backgroundColor
        border.color: Kirigami.Theme.disabledTextColor
        opacity: 0.85

        Kirigami.Icon {
            anchors.centerIn: parent
            width: Kirigami.Units.iconSizes.small
            height: width
            source: "transform-move-vertical"
        }
    }
}
