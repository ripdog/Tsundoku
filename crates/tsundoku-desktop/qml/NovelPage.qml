import QtQuick
import QtQuick.Layouts
import QtQuick.Controls as Controls
import org.kde.kirigami as Kirigami
import org.kde.kirigami.delegates as Delegates
import nz.tsundoku.app

Kirigami.ScrollablePage {
    id: page

    required property string novelKey
    property var detail: null
    readonly property var novel: detail ? detail.novel : null
    readonly property var position: novel ? novel.position : null

    title: novel ? (novel.translated_title || novel.title || novelKey) : novelKey

    function showNames() {
        namesDialog.open()
    }

    function reload() {
        const value = applicationWindow().unwrap(Backend.novel(novelKey))
        if (value !== null)
            detail = value
    }

    actions: [
        Kirigami.Action {
            text: page.position ? "Continue Reading" : "Start Reading"
            icon.name: "media-playback-start"
            enabled: page.detail !== null && page.detail.chapters.length > 0
            onTriggered: applicationWindow().openReader(
                page.novelKey,
                page.position ? page.position.number : page.detail.chapters[0].number)
        },
        Kirigami.Action {
            text: "Get New Chapters"
            icon.name: "download"
            enabled: page.novel !== null && !!page.novel.source_url
            tooltip: enabled ? "Download and translate chapters not yet in the library"
                             : "Run a job from the novel's URL once to record where it comes from"
            onTriggered: {
                const id = applicationWindow().unwrap(Backend.enqueue(JSON.stringify({ url: page.novel.source_url })))
                if (id !== null)
                    applicationWindow().showPassiveNotification("Added to the job queue")
            }
        },
        Kirigami.Action {
            text: "Names"
            icon.name: "im-user"
            onTriggered: page.showNames()
        },
        Kirigami.Action {
            text: "Translate Again…"
            icon.name: "view-refresh"
            enabled: page.novel !== null && !!page.novel.source_url
            displayHint: Kirigami.DisplayHint.AlwaysHide
            onTriggered: applicationWindow().addJob(page.novel.source_url, true)
        }
    ]

    Component.onCompleted: reload()

    Timer {
        id: refresh
        interval: 2000
        onTriggered: page.reload()
    }

    Connections {
        target: Backend
        function onQueueChanged() { if (!refresh.running) refresh.start() }
        function onLibraryChanged() { page.reload() }
    }

    NamesDialog {
        id: namesDialog
        novelKey: page.novelKey
    }

    ListView {
        id: list
        model: page.detail ? page.detail.chapters : []

        header: ColumnLayout {
            width: list.width
            spacing: Kirigami.Units.smallSpacing

            Kirigami.Heading {
                Layout.fillWidth: true
                Layout.margins: Kirigami.Units.largeSpacing
                Layout.bottomMargin: 0
                visible: page.novel !== null && !!page.novel.title
                text: page.novel ? (page.novel.title || "") : ""
                level: 3
                wrapMode: Text.Wrap
            }
            Controls.Label {
                Layout.fillWidth: true
                Layout.margins: Kirigami.Units.largeSpacing
                Layout.topMargin: 0
                visible: page.novel !== null
                wrapMode: Text.Wrap
                opacity: 0.8
                text: page.novel
                    ? page.novel.site + " · " + page.novel.translated + " of "
                      + page.novel.chapters + " chapters translated"
                      + (page.position ? " · reading chapter " + page.position.number : "")
                    : ""
            }
            Kirigami.Separator { Layout.fillWidth: true }
        }

        delegate: Delegates.SubtitleDelegate {
            required property var modelData
            width: ListView.view.width
            highlighted: page.position !== null && page.position.number === modelData.number
            text: modelData.number + ". " + (modelData.translated_title || modelData.title)
            subtitle: (modelData.translated_title ? modelData.title + " · " : "")
                      + (modelData.translations === 0 ? "Not translated"
                         : modelData.translations === 1 ? "Translated"
                         : modelData.translations + " translations")
            icon.name: modelData.translations > 0 ? "document-preview" : "document-edit-sign"
            onClicked: applicationWindow().openReader(page.novelKey, modelData.number)
        }

        Kirigami.PlaceholderMessage {
            anchors.centerIn: parent
            width: parent.width - Kirigami.Units.gridUnit * 4
            visible: page.detail !== null && list.count === 0
            text: "No chapters yet"
        }
    }
}
