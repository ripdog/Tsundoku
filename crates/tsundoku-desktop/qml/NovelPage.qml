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
    /// The chapters jobs are working on: { status, detail } by chapter number.
    property var activity: ({})
    property string lastResponse: ""

    title: novel ? (novel.translated_title || novel.title || novelKey) : novelKey

    function showNames() {
        namesDialog.open()
    }

    /// Opens the menu of the `index`th chapter (for snapshots).
    function showChapterMenu(index) {
        chapterMenu.show(detail.chapters[index])
    }

    function reload() {
        const response = Backend.novel(novelKey)
        if (response === lastResponse)
            return
        const value = applicationWindow().unwrap(response)
        if (value === null)
            return
        lastResponse = response
        // A new model would put the list back at the top.
        const offset = list.contentY - list.originY
        const keepPlace = detail !== null
        const current = position ? position.number : null
        detail = value
        if (keepPlace) {
            list.forceLayout()
            list.contentY = list.originY + offset
        }
        if (position && position.number !== current)
            Qt.callLater(showCurrentChapter)
    }

    /// Scrolls to the chapter being read, unless it is already in view.
    function showCurrentChapter() {
        if (!position || list.height <= 0)
            return
        const index = detail.chapters.findIndex(chapter => chapter.number === position.number)
        if (index < 0)
            return
        const item = list.itemAtIndex(index)
        if (item === null || item.y < list.contentY
                || item.y + item.height > list.contentY + list.height)
            list.positionViewAtIndex(index, ListView.Center)
    }

    function updateActivity() {
        const response = JSON.parse(Backend.chaptersInProgress(novelKey))
        if (!response.ok)
            return
        const finished = Object.keys(activity).some(number => !(number in response.value))
        activity = response.value
        // Show at once that a chapter is translated.
        if (finished)
            reload()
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
            tooltip: enabled ? "Download chapters not yet in the library"
                             : "Run a job from the novel's URL once to record where it comes from"
            onTriggered: applicationWindow().getNewChapters(page.novel.source_url)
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
            onTriggered: applicationWindow().addJob(page.novel.source_url, true, 0, 0,
                                                    page.novel.scout_limit)
        },
        Kirigami.Action {
            text: "Open on " + (page.novel ? applicationWindow().siteName(page.novel.site) : "Site")
            icon.name: "internet-services"
            enabled: page.novel !== null && !!page.novel.source_url
            displayHint: Kirigami.DisplayHint.AlwaysHide
            onTriggered: Qt.openUrlExternally(page.novel.source_url)
        },
        Kirigami.Action {
            text: "Copy Link"
            icon.name: "edit-copy"
            enabled: page.novel !== null && !!page.novel.source_url
            displayHint: Kirigami.DisplayHint.AlwaysHide
            onTriggered: applicationWindow().copyText(page.novel.source_url, "Link")
        }
    ]

    Component.onCompleted: {
        reload()
        updateActivity()
    }

    Timer {
        id: refresh
        interval: 2000
        onTriggered: page.reload()
    }

    Connections {
        target: Backend
        function onQueueChanged() {
            page.updateActivity()
            if (!refresh.running)
                refresh.start()
        }
        function onLibraryChanged() { page.reload() }
    }

    NamesDialog {
        id: namesDialog
        novelKey: page.novelKey
    }

    /// A chapter's right-click (or press-and-hold) menu.
    Controls.Menu {
        id: chapterMenu

        /// A ChapterItem.
        property var chapter: null
        readonly property bool canTranslate: page.novel !== null && !!page.novel.source_url

        function show(chapter) {
            chapterMenu.chapter = chapter
            popup()
        }

        Controls.Action {
            text: "Read"
            icon.name: "document-preview"
            onTriggered: applicationWindow().openReader(page.novelKey, chapterMenu.chapter.number)
        }
        Controls.Action {
            text: "Read Original"
            icon.name: "languages"
            onTriggered: applicationWindow().openReader(page.novelKey, chapterMenu.chapter.number, true)
        }
        Controls.Action {
            text: "Set as Current Chapter"
            icon.name: "bookmark-new"
            enabled: chapterMenu.chapter !== null
                     && (page.position === null || page.position.number !== chapterMenu.chapter.number)
            onTriggered: {
                // The start of the chapter, in source paragraphs.
                if (applicationWindow().unwrap(Backend.savePosition(
                        page.novelKey, chapterMenu.chapter.number, "", true, 0, 0)) !== null)
                    page.reload()
            }
        }
        Controls.MenuSeparator {}
        Controls.Action {
            text: chapterMenu.chapter && chapterMenu.chapter.translations > 0 ? "Translate Again…" : "Translate…"
            icon.name: "view-refresh"
            enabled: chapterMenu.canTranslate
            onTriggered: applicationWindow().addJob(page.novel.source_url, chapterMenu.chapter.translations > 0,
                                                    chapterMenu.chapter.number, chapterMenu.chapter.number,
                                                    page.novel.scout_limit)
        }
        Controls.MenuSeparator {}
        Controls.Action {
            text: "Open on " + (page.novel ? applicationWindow().siteName(page.novel.site) : "Site")
            icon.name: "internet-services"
            enabled: chapterMenu.chapter !== null && !!chapterMenu.chapter.source_url
            onTriggered: Qt.openUrlExternally(chapterMenu.chapter.source_url)
        }
        Controls.Action {
            text: "Copy Link"
            icon.name: "edit-copy"
            enabled: chapterMenu.chapter !== null && !!chapterMenu.chapter.source_url
            onTriggered: applicationWindow().copyText(chapterMenu.chapter.source_url, "Link")
        }
    }

    ListView {
        id: list
        model: page.detail ? page.detail.chapters : []

        LineWheelHandler { flickable: list }

        header: ColumnLayout {
            width: list.width
            spacing: Kirigami.Units.smallSpacing

            // The header lies above row 0 and grows upwards, out of view, as the title
            // loads; a view at the top goes along to keep it in sight.
            property real lastHeight: 0
            onHeightChanged: {
                if (Math.abs(list.contentY + lastHeight) < 2)
                    Qt.callLater(list.positionViewAtBeginning)
                lastHeight = height
            }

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
            id: chapterRow
            required property var modelData
            readonly property var activity: page.activity[modelData.number] || null
            width: ListView.view.width
            highlighted: page.position !== null && page.position.number === modelData.number
            text: modelData.number + ". " + (modelData.translated_title || modelData.title)
            subtitle: (modelData.translated_title ? modelData.title + " · " : "")
                      + (activity !== null ? activity.status
                         : modelData.translations === 0 ? "Not translated"
                         : modelData.translations === 1 ? "Translated"
                         : modelData.translations + " translations")
            icon.name: modelData.translations > 0 ? "document-preview" : "document-edit-sign"
            onClicked: applicationWindow().openReader(page.novelKey, modelData.number)
            onPressAndHold: chapterMenu.show(modelData)

            contentItem: RowLayout {
                spacing: Kirigami.Units.largeSpacing

                Item {
                    implicitWidth: Kirigami.Units.iconSizes.smallMedium
                    implicitHeight: Kirigami.Units.iconSizes.smallMedium

                    Kirigami.Icon {
                        anchors.fill: parent
                        visible: chapterRow.activity === null
                        source: chapterRow.icon.name
                        selected: chapterRow.highlighted || chapterRow.down
                    }
                    Loader {
                        anchors.fill: parent
                        active: chapterRow.activity !== null
                        sourceComponent: Controls.BusyIndicator { padding: 0 }
                    }
                }
                Delegates.TitleSubtitle {
                    Layout.fillWidth: true
                    title: chapterRow.text
                    subtitle: chapterRow.subtitle
                    selected: chapterRow.highlighted || chapterRow.down
                    font: chapterRow.font
                }
            }

            TapHandler {
                acceptedButtons: Qt.RightButton
                onTapped: chapterMenu.show(chapterRow.modelData)
            }
        }

        Kirigami.PlaceholderMessage {
            anchors.centerIn: parent
            width: parent.width - Kirigami.Units.gridUnit * 4
            visible: page.detail !== null && list.count === 0
            text: "No chapters yet"
        }
    }
}
