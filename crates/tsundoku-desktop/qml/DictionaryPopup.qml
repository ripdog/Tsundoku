import QtQuick
import QtQuick.Layouts
import QtQuick.Controls as Controls
import org.kde.kirigami as Kirigami
import nz.tsundoku.app

/// Shows what the dictionary says about a word in a text, beside the word, and marks
/// the word by selecting it. [DictionaryHover] says what the pointer is on.
Controls.Popup {
    id: root

    /// The reader would rather not be offered a dictionary.
    signal declined()

    /// The text with the word, and where in it the word is.
    property TextEdit edit: null
    property int start: -1
    property int end: -1
    /// The dictionary's answer: { lookup, source }.
    property var answer: null
    /// The dictionary itself, shown while there is none to ask.
    property var status: null

    /// What the pointer has moved to but not yet rested on.
    property TextEdit nextEdit: null
    property int nextIndex: -1
    /// The pointer is on the word.
    property bool onWord: false

    /// Where the pointer was last, in the window.
    property point pointer: Qt.point(-1, -1)

    /// Whether the pointer moved, now being at `position`. Text scrolling under a
    /// pointer that rests is not the reader pointing at words.
    function moved(position) {
        const moved = position.x !== pointer.x || position.y !== pointer.y
        pointer = Qt.point(position.x, position.y)
        return moved
    }

    /// The pointer is on the character at `index` of `edit`, or on none (-1).
    function point(edit, index) {
        if (index < 0) {
            leave(edit)
            return
        }
        nextEdit = edit
        nextIndex = index
        onWord = visible && edit === root.edit && index >= start && index < end
        if (onWord) {
            openTimer.stop()
            return
        }
        // The reader is selecting text.
        if (edit.selectedText !== "" && !marks(edit)) {
            openTimer.stop()
            return
        }
        openTimer.restart()
    }

    /// The pointer left the text of `edit`, perhaps for this popup.
    function leave(edit) {
        // It may be in another text, which can hear of it first.
        if (edit !== nextEdit)
            return
        openTimer.stop()
        onWord = false
        if (visible)
            closeTimer.restart()
    }

    function hide() {
        openTimer.stop()
        closeTimer.stop()
        close()
    }

    /// Whether what is selected in `edit` is the word, and not the reader's selection.
    function marks(edit) {
        return edit === root.edit && edit.selectionStart === start && edit.selectionEnd === end
    }

    function unmark() {
        const marked = edit !== null && marks(edit)
        const old = edit
        edit = null
        if (marked)
            old.deselect()
    }

    function lookUp(edit, index) {
        const response = JSON.parse(Backend.lookUp(edit.getText(0, edit.length), index))
        unmark()
        if (!response.ok || response.value === null) {
            hide()
            return
        }
        answer = response.value
        const lookup = answer.lookup
        start = lookup ? lookup.start : index
        end = lookup ? lookup.start + lookup.length : index + 1
        if (!lookup)
            updateStatus()
        root.edit = edit
        edit.select(start, end)
        scroller.contentY = 0
        place()
        onWord = true
        closeTimer.stop()
        open()
    }

    function updateStatus() {
        const response = JSON.parse(Backend.dictionary())
        status = response.ok ? response.value : null
    }

    /// Goes under the word, or above it where there is more room.
    function place() {
        if (edit === null)
            return
        const word = edit.positionToRectangle(start)
        const corner = edit.mapToItem(parent, word.x, word.y)
        const below = parent.height - (corner.y + word.height)
        const above = corner.y
        const wanted = Math.min(contents.implicitHeight + topPadding + bottomPadding,
                                Kirigami.Units.gridUnit * 20)
        const under = below >= wanted || below >= above
        height = Math.min(wanted, (under ? below : above) - Kirigami.Units.smallSpacing)
        x = Math.max(0, Math.min(corner.x, parent.width - width))
        y = under ? corner.y + word.height : corner.y - height
    }

    width: Math.min(Kirigami.Units.gridUnit * 24, parent.width)
    padding: Kirigami.Units.largeSpacing
    // The keys go on scrolling the text.
    focus: false
    closePolicy: Controls.Popup.CloseOnPressOutside
    onClosed: unmark()

    Timer {
        id: openTimer
        // Long enough to pass over words on the way to another.
        interval: Kirigami.Units.shortDuration * 1.5
        onTriggered: if (root.nextEdit !== null) root.lookUp(root.nextEdit, root.nextIndex)
    }
    Timer {
        id: closeTimer
        // Long enough to get from the word into the popup.
        interval: Kirigami.Units.longDuration * 1.5
        onTriggered: if (!inside.hovered && !root.onWord) root.close()
    }

    Connections {
        target: root.edit
        function onSelectedTextChanged() {
            // The reader started a selection of their own.
            if (root.edit !== null && !root.marks(root.edit))
                root.hide()
        }
    }
    Connections {
        target: Backend
        enabled: root.visible && root.answer !== null && root.answer.lookup === null
        function onDictionaryChanged() {
            root.updateStatus()
            if (root.status !== null && root.status.installed)
                root.lookUp(root.edit, root.start)
        }
    }

    component Chip: Controls.Label {
        property color tint: Kirigami.Theme.textColor
        font: Kirigami.Theme.smallFont
        leftPadding: Kirigami.Units.smallSpacing
        rightPadding: Kirigami.Units.smallSpacing
        background: Rectangle {
            radius: Kirigami.Units.cornerRadius
            color: Qt.alpha(parent.tint, 0.18)
        }
    }

    contentItem: Item {
        HoverHandler {
            id: inside
            onPointChanged: if (hovered) root.moved(point.scenePosition)
            onHoveredChanged: if (!hovered) closeTimer.restart()
        }

        Controls.ScrollView {
            anchors.fill: parent
            contentWidth: availableWidth

            Flickable {
                id: scroller
                contentHeight: contents.implicitHeight
                boundsBehavior: Flickable.StopAtBounds
                clip: true

                ColumnLayout {
                    id: contents
                    // Beside the scroll bar, so that its coming and going changes nothing.
                    width: root.availableWidth - Kirigami.Units.gridUnit
                    spacing: Kirigami.Units.largeSpacing
                    onImplicitHeightChanged: if (root.visible) root.place()

                    ColumnLayout {
                        visible: root.answer !== null && root.answer.lookup === null
                        spacing: Kirigami.Units.largeSpacing

                        Controls.Label {
                            Layout.fillWidth: true
                            wrapMode: Text.Wrap
                            text: "Point at Japanese words to see what they mean. The dictionary (JMdict) is a 13 MB download, and then works offline."
                        }
                        Controls.Label {
                            Layout.fillWidth: true
                            visible: text !== ""
                            wrapMode: Text.Wrap
                            color: Kirigami.Theme.negativeTextColor
                            text: root.status && root.status.error ? root.status.error : ""
                        }
                        Controls.ProgressBar {
                            Layout.fillWidth: true
                            visible: root.status !== null && root.status.activity !== null
                            indeterminate: root.status === null || root.status.progress === null
                            value: root.status && root.status.progress !== null ? root.status.progress : 0
                        }
                        RowLayout {
                            visible: root.status !== null && root.status.activity === null
                            Controls.Button {
                                text: "Download Dictionary"
                                icon.name: "download"
                                onClicked: Backend.installDictionary()
                            }
                            Controls.Button {
                                text: "No Thanks"
                                onClicked: {
                                    root.hide()
                                    root.declined()
                                }
                            }
                        }
                    }

                    Repeater {
                        model: root.answer && root.answer.lookup ? root.answer.lookup.found : []

                        delegate: ColumnLayout {
                            id: entry
                            required property var modelData
                            required property int index
                            Layout.fillWidth: true
                            spacing: Kirigami.Units.smallSpacing

                            Kirigami.Separator {
                                Layout.fillWidth: true
                                Layout.bottomMargin: Kirigami.Units.smallSpacing
                                visible: entry.index > 0
                            }

                            GridLayout {
                                Layout.fillWidth: true
                                // The chips go beside the word, or under a long one.
                                columns: word.implicitWidth + columnSpacing + chips.implicitWidth <= contents.width ? 2 : 1
                                columnSpacing: Kirigami.Units.largeSpacing
                                rowSpacing: Kirigami.Units.smallSpacing

                                // The word, with how to read it above.
                                Row {
                                    id: word
                                    Repeater {
                                        model: entry.modelData.ruby
                                        delegate: Column {
                                            id: piece
                                            required property var modelData
                                            Controls.Label {
                                                anchors.horizontalCenter: parent.horizontalCenter
                                                visible: entry.modelData.ruby.some(piece => piece.reading)
                                                text: piece.modelData.reading || " "
                                                font.pointSize: Kirigami.Theme.defaultFont.pointSize
                                            }
                                            Controls.Label {
                                                anchors.horizontalCenter: parent.horizontalCenter
                                                text: piece.modelData.text
                                                font.pointSize: Kirigami.Theme.defaultFont.pointSize
                                                                * (entry.modelData.headword.length > 12 ? 1.2 : 2)
                                            }
                                        }
                                    }
                                }
                                Row {
                                    id: chips
                                    Layout.alignment: Qt.AlignBottom
                                    Layout.bottomMargin: Kirigami.Units.smallSpacing
                                    spacing: Kirigami.Units.smallSpacing
                                    Chip {
                                        visible: entry.modelData.common
                                        text: "★ common"
                                        tint: Kirigami.Theme.positiveTextColor
                                    }
                                    Chip {
                                        visible: entry.modelData.rank !== null
                                        text: "top " + Math.ceil(entry.modelData.rank / 1000) + "k"
                                        tint: Kirigami.Theme.positiveTextColor
                                    }
                                    Chip {
                                        visible: entry.modelData.also !== null
                                        text: "also " + entry.modelData.also
                                    }
                                }
                            }

                            Controls.Label {
                                Layout.fillWidth: true
                                visible: entry.modelData.inflection !== null
                                wrapMode: Text.Wrap
                                opacity: 0.8
                                text: "↳ " + entry.modelData.inflection
                            }

                            Repeater {
                                model: entry.modelData.meanings

                                delegate: ColumnLayout {
                                    id: meaning
                                    required property var modelData
                                    required property int index
                                    readonly property bool only: entry.modelData.meanings.length === 1
                                    Layout.fillWidth: true
                                    spacing: Kirigami.Units.smallSpacing / 2

                                    Flow {
                                        Layout.fillWidth: true
                                        visible: meaning.modelData.parts_of_speech.length > 0
                                        spacing: Kirigami.Units.smallSpacing
                                        Repeater {
                                            model: meaning.modelData.parts_of_speech
                                            delegate: Chip {
                                                required property string modelData
                                                text: modelData
                                                tint: Kirigami.Theme.linkColor
                                            }
                                        }
                                    }
                                    Controls.Label {
                                        Layout.fillWidth: true
                                        Layout.leftMargin: Kirigami.Units.largeSpacing
                                        wrapMode: Text.Wrap
                                        textFormat: Text.PlainText
                                        text: meaning.only
                                              ? meaning.modelData.glosses.map(gloss => "• " + gloss).join("\n")
                                              : (meaning.index + 1) + ". " + meaning.modelData.glosses.join("; ")
                                    }
                                    Controls.Label {
                                        Layout.fillWidth: true
                                        Layout.leftMargin: Kirigami.Units.largeSpacing
                                        visible: meaning.modelData.notes.length > 0
                                        wrapMode: Text.Wrap
                                        textFormat: Text.PlainText
                                        font: Kirigami.Theme.smallFont
                                        opacity: 0.7
                                        text: meaning.modelData.notes.join(" · ")
                                    }
                                    Controls.Label {
                                        Layout.fillWidth: true
                                        Layout.leftMargin: Kirigami.Units.largeSpacing
                                        visible: meaning.modelData.example !== null
                                        wrapMode: Text.Wrap
                                        textFormat: Text.PlainText
                                        opacity: 0.7
                                        text: meaning.modelData.example
                                              ? meaning.modelData.example.text + "\n" + meaning.modelData.example.english : ""
                                    }
                                }
                            }
                        }
                    }

                    Controls.Label {
                        visible: root.answer !== null && root.answer.source !== null
                        font: Kirigami.Theme.smallFont
                        opacity: 0.5
                        text: root.answer && root.answer.source ? root.answer.source : ""
                    }
                }
            }
        }
    }
}
