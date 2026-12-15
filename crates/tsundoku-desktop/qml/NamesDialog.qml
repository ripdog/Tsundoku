import QtQuick
import QtQuick.Layouts
import QtQuick.Controls as Controls
import org.kde.kirigami as Kirigami
import nz.tsundoku.app

/// A novel's names, editable. Changes apply to chapters translated afterwards.
Kirigami.Dialog {
    id: dialog

    required property string novelKey
    property var names: []

    title: "Names"
    preferredWidth: Kirigami.Units.gridUnit * 30
    preferredHeight: Kirigami.Units.gridUnit * 28
    standardButtons: Kirigami.Dialog.Close

    function reload() {
        const value = applicationWindow().unwrap(Backend.names(novelKey))
        if (value !== null)
            names = value
    }

    onOpened: reload()

    ListView {
        id: list
        model: dialog.names
        clip: true

        LineWheelHandler { flickable: list }

        header: Controls.Label {
            width: list.width
            padding: Kirigami.Units.largeSpacing
            wrapMode: Text.Wrap
            opacity: 0.8
            text: "Names are replaced before translation, so changes apply to chapters translated afterwards. Clear a name to stop replacing it."
        }

        delegate: Controls.Control {
            id: row
            required property var modelData
            width: ListView.view.width
            padding: Kirigami.Units.smallSpacing
            leftPadding: Kirigami.Units.largeSpacing
            rightPadding: Kirigami.Units.largeSpacing

            contentItem: RowLayout {
                spacing: Kirigami.Units.largeSpacing
                Controls.Label {
                    text: row.modelData.original
                    font.pointSize: Kirigami.Theme.defaultFont.pointSize * 1.2
                    Layout.preferredWidth: Kirigami.Units.gridUnit * 7
                    elide: Text.ElideRight
                }
                Controls.TextField {
                    id: english
                    Layout.fillWidth: true
                    text: row.modelData.english
                    onEditingFinished: {
                        if (text === row.modelData.english)
                            return
                        if (applicationWindow().unwrap(Backend.setName(
                                dialog.novelKey, row.modelData.original, text, row.modelData.part)) !== null)
                            dialog.reload()
                    }
                }
                Controls.Label {
                    text: row.modelData.manual ? "set by hand"
                          : row.modelData.votes + (row.modelData.votes === 1 ? " vote" : " votes")
                    opacity: 0.7
                    Layout.preferredWidth: Kirigami.Units.gridUnit * 5
                }
            }
        }

        Kirigami.PlaceholderMessage {
            anchors.centerIn: parent
            width: parent.width - Kirigami.Units.gridUnit * 4
            visible: list.count === 0
            text: "No names yet"
            explanation: "Names are found when a job scouts chapters before translating them."
        }
    }
}
