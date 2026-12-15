import QtQuick
import QtQuick.Layouts
import QtQuick.Controls as Controls
import org.kde.kirigami as Kirigami
import nz.tsundoku.app

/// Edits the names a job found before it starts translating.
Kirigami.ScrollablePage {
    id: page
    title: "Review Names"

    required property int jobId
    property var rows: []
    readonly property var parts: ["given", "family", "unknown"]

    function reload() {
        const value = applicationWindow().unwrap(Backend.reviewNames(jobId))
        if (value !== null)
            rows = value
    }

    function update(index, field, value) {
        rows[index][field] = value
    }

    function submit() {
        if (applicationWindow().unwrap(Backend.submitReview(jobId, JSON.stringify(rows))) !== null) {
            applicationWindow().showPassiveNotification("Names saved; translation continues")
            applicationWindow().pageStack.pop()
        }
    }

    actions: [
        Kirigami.Action {
            text: "Save and Continue"
            icon.name: "dialog-ok-apply"
            onTriggered: page.submit()
        },
        Kirigami.Action {
            text: "Add Name"
            icon.name: "list-add"
            onTriggered: {
                page.rows = page.rows.concat([{ original: "", english: "", part: "unknown" }])
                list.positionViewAtEnd()
            }
        }
    ]

    Component.onCompleted: reload()

    ListView {
        id: list
        model: page.rows

        LineWheelHandler { flickable: list }

        header: Controls.Label {
            width: list.width
            padding: Kirigami.Units.largeSpacing
            wrapMode: Text.Wrap
            text: "These names are replaced with their English spelling before translating, so every chapter uses the same spelling. Fix any that are wrong, clear the English to stop replacing a name, or add names that were missed. Only names you change are pinned; the rest keep following later scouting."
        }

        delegate: Controls.Control {
            id: row
            required property var modelData
            required property int index
            width: ListView.view.width
            padding: Kirigami.Units.smallSpacing
            leftPadding: Kirigami.Units.largeSpacing
            rightPadding: Kirigami.Units.largeSpacing

            contentItem: RowLayout {
                spacing: Kirigami.Units.largeSpacing
                Controls.TextField {
                    Layout.preferredWidth: Kirigami.Units.gridUnit * 8
                    text: row.modelData.original
                    readOnly: row.modelData.original !== "" && row.index < list.count
                    placeholderText: "Original"
                    font.pointSize: Kirigami.Theme.defaultFont.pointSize * 1.15
                    onTextEdited: page.update(row.index, "original", text)
                }
                Controls.TextField {
                    Layout.fillWidth: true
                    text: row.modelData.english
                    placeholderText: "English (empty: do not replace)"
                    onTextEdited: page.update(row.index, "english", text)
                }
                Controls.ComboBox {
                    model: page.parts
                    currentIndex: Math.max(0, page.parts.indexOf(row.modelData.part))
                    onActivated: page.update(row.index, "part", currentText)
                }
            }
        }

        Kirigami.PlaceholderMessage {
            anchors.centerIn: parent
            width: parent.width - Kirigami.Units.gridUnit * 4
            visible: list.count === 0
            text: "No names found"
            explanation: "Save and continue to start translating, or add names yourself."
        }
    }
}
