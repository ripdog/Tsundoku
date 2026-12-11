import QtQuick
import QtQuick.Controls as Controls
import org.kde.kirigami as Kirigami
import nz.tsundoku.app

Kirigami.ApplicationWindow {
    id: root
    title: "Tsundoku"
    width: 1000
    height: 700

    Timer {
        running: Backend.snapshotPath !== ""
        interval: 1500
        onTriggered: {
            Backend.snapshot(root)
            Qt.quit()
        }
    }

    pageStack.initialPage: Kirigami.Page {
        title: "Library"
        Controls.Label {
            anchors.centerIn: parent
            text: "Tsundoku " + Backend.version
        }
    }
}
