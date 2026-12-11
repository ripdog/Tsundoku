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

    function reload() {
        const value = applicationWindow().unwrap(Backend.novels())
        if (value !== null)
            novels = value
    }

    function describe(novel) {
        let parts = [novel.translated + " of " + novel.chapters + " chapters translated"]
        if (novel.position)
            parts.push("reading chapter " + novel.position.number)
        return parts.join(" · ")
    }

    actions: [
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

    header: Controls.ToolBar {
        visible: page.novels.length > 0
        Kirigami.SearchField {
            anchors.fill: parent
            anchors.margins: Kirigami.Units.smallSpacing
            onTextChanged: page.filter = text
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

    ListView {
        id: list
        model: page.shown

        delegate: Delegates.SubtitleDelegate {
            required property var modelData
            width: ListView.view.width
            icon.name: "story-editor"
            text: modelData.translated_title || modelData.title || modelData.key
            subtitle: (modelData.translated_title && modelData.title ? modelData.title.trim() + " · " : "")
                      + page.describe(modelData)
            onClicked: applicationWindow().openNovel(modelData.key)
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
