import QtCore
import QtQuick
import QtQuick.Layouts
import QtQuick.Controls as Controls
import org.kde.kirigami as Kirigami
import org.kde.kirigami.delegates as Delegates
import nz.tsundoku.app

Kirigami.ScrollablePage {
    id: page
    title: "Library"

    property var novels: []
    property string filter: ""
    property bool importing: false

    readonly property var shown: novels.filter(novel => {
        if (filter === "")
            return true
        const needle = filter.toLowerCase()
        return [novel.translated_title, novel.title, novel.source_id]
            .some(text => text && text.toLowerCase().includes(needle))
    })

    Settings {
        id: prefs
        category: "Library"
        /// translated, added, read or title.
        property string sort: "translated"
    }

    readonly property var sorts: [
        { value: "translated", text: "Last translated", verb: "translated", field: "translated_ms" },
        { value: "added", text: "Date added", verb: "added", field: "added_ms" },
        { value: "read", text: "Last read", verb: "read", field: "read_ms" },
        { value: "title", text: "Title" }
    ]
    readonly property var currentSort: sorts.find(sort => sort.value === prefs.sort) || sorts[0]

    /// The novel read most recently that still has its chapter, for "Continue Reading".
    readonly property var lastRead: novels.reduce((best, novel) =>
        novel.read_ms && novel.resume_chapter !== null && (best === null || novel.read_ms > best.read_ms)
            ? novel : best, null)

    /// The novel whose names the names dialog shows.
    property string namesKey: ""

    /// Opens the menu of the `index`th novel shown (for snapshots).
    function showMenu(index) {
        novelMenu.show(shown[index])
    }

    function reload() {
        const value = applicationWindow().unwrap(Backend.novels(prefs.sort))
        if (value !== null)
            novels = value
    }

    /// "today 14:05", or a date.
    function when(ms) {
        const date = new Date(ms)
        return new Date().toDateString() === date.toDateString()
            ? "today " + date.toLocaleTimeString(Qt.locale(), Locale.ShortFormat)
            : date.toLocaleDateString(Qt.locale(), Locale.ShortFormat)
    }

    function describe(novel) {
        let parts = [novel.translated + " of " + novel.chapters + " chapters translated"]
        if (novel.position)
            parts.push("reading chapter " + novel.position.number)
        const sort = currentSort
        if (sort.field && novel[sort.field])
            parts.push(sort.verb + " " + when(novel[sort.field]))
        return parts.join(" · ")
    }

    actions: [
        Kirigami.Action {
            text: "Continue Reading"
            icon.name: "media-playback-start"
            visible: page.lastRead !== null
            shortcut: "Ctrl+R"
            tooltip: page.lastRead
                ? (page.lastRead.translated_title || page.lastRead.title || page.lastRead.key)
                  + ", chapter " + page.lastRead.resume_chapter + " (Ctrl+R)"
                : ""
            onTriggered: applicationWindow().continueReading(page.lastRead)
        },
        Kirigami.Action {
            text: "Add Novel"
            icon.name: "list-add"
            onTriggered: applicationWindow().addJob()
        },
        Kirigami.Action {
            text: page.importing ? "Importing…" : "Import Old Folders"
            icon.name: "document-import"
            enabled: !page.importing
            displayHint: Kirigami.DisplayHint.AlwaysHide
            onTriggered: {
                page.importing = true
                Backend.importLibrary("")
            }
        }
    ]

    // Not a ToolBar: above one of those Kirigami leaves out the line under the page's
    // title, so the line would not run on across the page beside this one.
    header: Controls.Control {
        visible: page.novels.length > 0
        padding: Kirigami.Units.mediumSpacing
        contentItem: RowLayout {
            spacing: Kirigami.Units.smallSpacing
            Kirigami.SearchField {
                Layout.fillWidth: true
                onTextChanged: page.filter = text
            }
            Controls.Label { text: "Sort:" }
            Controls.ComboBox {
                model: page.sorts
                textRole: "text"
                valueRole: "value"
                currentIndex: Math.max(0, page.sorts.findIndex(sort => sort.value === prefs.sort))
                onActivated: {
                    prefs.sort = currentValue
                    page.reload()
                }
            }
        }
    }

    Component.onCompleted: reload()

    // Jobs add chapters as they go; refresh at most every couple of seconds.
    Timer {
        id: refresh
        interval: 2000
        onTriggered: page.reload()
    }

    Connections {
        target: Backend
        function onQueueChanged() { if (!refresh.running) refresh.start() }
        function onLibraryChanged() { page.reload() }
        function onImportFinished(result) {
            page.importing = false
            const value = applicationWindow().unwrap(result)
            if (value !== null) {
                applicationWindow().showPassiveNotification(
                    "Imported " + value.imported.length + " novels"
                    + (value.skipped > 0 ? ", skipped " + value.skipped + " folders" : ""))
            }
        }
    }

    NovelMenu {
        id: novelMenu
        onNamesRequested: novelKey => {
            page.namesKey = novelKey
            namesDialog.open()
        }
    }

    NamesDialog {
        id: namesDialog
        novelKey: page.namesKey
    }

    ListView {
        id: list
        model: page.shown

        LineWheelHandler { flickable: list }

        delegate: Delegates.SubtitleDelegate {
            id: row
            required property var modelData
            subtitle: (modelData.translated_title && modelData.title ? modelData.title.trim() + " · " : "")
                      + page.describe(modelData)

            width: ListView.view.width
            icon.name: "story-editor"
            text: modelData.translated_title || modelData.title || modelData.key
            onClicked: applicationWindow().openStory(modelData)
            onPressAndHold: novelMenu.show(modelData)

            TapHandler {
                acceptedButtons: Qt.RightButton
                onTapped: novelMenu.show(row.modelData)
            }

            contentItem: RowLayout {
                spacing: Kirigami.Units.smallSpacing

                Delegates.IconTitleSubtitle {
                    Layout.fillWidth: true
                    icon: icon.fromControlsIcon(row.icon)
                    title: row.text
                    subtitle: row.subtitle
                    selected: row.highlighted || row.down
                    font: row.font
                }
                Controls.ToolButton {
                    visible: row.modelData.resume_chapter !== null
                    icon.name: "media-playback-start"
                    text: row.modelData.position ? "Continue" : "Start"
                    display: page.width > Kirigami.Units.gridUnit * 30
                        ? Controls.AbstractButton.TextBesideIcon : Controls.AbstractButton.IconOnly
                    onClicked: applicationWindow().continueReading(row.modelData)
                    Controls.ToolTip.visible: hovered
                    Controls.ToolTip.delay: Kirigami.Units.toolTipDelay
                    Controls.ToolTip.text: (row.modelData.position ? "Continue at chapter " : "Start at chapter ")
                        + row.modelData.resume_chapter
                }
            }
        }

        Kirigami.PlaceholderMessage {
            anchors.centerIn: parent
            width: parent.width - Kirigami.Units.gridUnit * 4
            visible: list.count === 0
            icon.name: page.novels.length === 0 ? "bookmarks" : "edit-find"
            text: page.novels.length === 0 ? "Your library is empty" : "No novels match"
            explanation: page.novels.length === 0
                ? "Add a novel by its URL to download and translate it, or import story folders from an older version of Tsundoku."
                : ""
            helpfulAction: page.novels.length === 0 ? addAction : null

            Kirigami.Action {
                id: addAction
                text: "Add Novel"
                icon.name: "list-add"
                onTriggered: applicationWindow().addJob()
            }
        }
    }
}
