import QtQuick
import QtQuick.Layouts
import QtQuick.Controls as Controls
import org.kde.kirigami as Kirigami
import org.kde.kirigami.delegates as Delegates
import nz.tsundoku.app

/// The first page: the novels read last, one click from where they were left off,
/// and the things done most often.
Kirigami.ScrollablePage {
    id: page
    title: "Home"

    /// A HomeView, once loaded.
    property var home: null
    readonly property var recent: home ? home.recent : []
    readonly property var jobs: home ? home.jobs : null

    /// The novel whose names the names dialog shows.
    property string namesKey: ""

    function reload() {
        const value = applicationWindow().unwrap(Backend.home())
        if (value !== null)
            home = value
    }

    function novelTitle(novel) {
        return novel.translated_title || novel.title || novel.key
    }

    /// "12 of 40 · Chapter 12: The Title · 3 more translated". Chapter titles often
    /// carry their number, so without one it says "Chapter 12 of 40".
    function describe(novel) {
        const of = novel.resume_chapter + " of " + novel.chapters
        let parts = novel.chapter_title ? [of, novel.chapter_title.trim()] : ["Chapter " + of]
        if (novel.translated_ahead > 0)
            parts.push(novel.translated_ahead + " more translated")
        return parts.join(" · ")
    }

    /// "2 running · 1 waiting", or that nothing is.
    function describeJobs() {
        if (jobs === null)
            return ""
        let parts = []
        if (jobs.needs_review > 0)
            parts.push(jobs.needs_review + " waiting for name review")
        if (jobs.running > 0)
            parts.push(jobs.running + " running")
        if (jobs.waiting > 0)
            parts.push(jobs.waiting + " queued")
        if (jobs.failed > 0)
            parts.push(jobs.failed + " failed")
        return parts.length > 0 ? parts.join(" · ") : "Nothing running"
    }

    actions: [
        Kirigami.Action {
            text: "Continue Reading"
            icon.name: "media-playback-start"
            visible: page.recent.length > 0
            shortcut: "Ctrl+R"
            tooltip: page.recent.length > 0
                ? page.novelTitle(page.recent[0]) + ", chapter " + page.recent[0].resume_chapter + " (Ctrl+R)"
                : ""
            onTriggered: applicationWindow().continueReading(page.recent[0])
        },
        Kirigami.Action {
            text: "Add Novel"
            icon.name: "list-add"
            onTriggered: applicationWindow().addJob()
        }
    ]

    Component.onCompleted: reload()

    // Jobs add chapters as they go, and the reader moves on through them: refresh at
    // most every couple of seconds.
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

    /// The chapter open in the reader: where to continue changes with it.
    readonly property string reading: {
        const reader = applicationWindow().reader
        return reader ? reader.novelKey + ":" + reader.number : ""
    }
    onReadingChanged: refresh.restart()
    onIsCurrentPageChanged: if (isCurrentPage) reload()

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

    ColumnLayout {
        spacing: Kirigami.Units.largeSpacing

        Kirigami.Heading {
            Layout.topMargin: Kirigami.Units.largeSpacing
            Layout.leftMargin: Kirigami.Units.largeSpacing
            level: 2
            text: "Continue Reading"
            visible: page.recent.length > 0
        }

        ColumnLayout {
            Layout.fillWidth: true
            spacing: 0
            visible: page.recent.length > 0

            Repeater {
                model: page.recent

                delegate: Delegates.SubtitleDelegate {
                    id: row
                    required property var modelData
                    required property int index

                    Layout.fillWidth: true
                    icon.name: "story-editor"
                    text: page.novelTitle(modelData)
                    subtitle: page.describe(modelData)
                    onClicked: applicationWindow().continueReading(modelData)
                    onPressAndHold: novelMenu.show(modelData)

                    Controls.ToolTip.visible: hovered
                    Controls.ToolTip.delay: Kirigami.Units.toolTipDelay
                    Controls.ToolTip.text: (modelData.position ? "Continue at chapter " : "Start at chapter ")
                        + modelData.resume_chapter + (index === 0 ? " (Ctrl+R)" : "")

                    TapHandler {
                        acceptedButtons: Qt.RightButton
                        onTapped: novelMenu.show(row.modelData)
                    }

                    contentItem: RowLayout {
                        spacing: Kirigami.Units.largeSpacing

                        Delegates.IconTitleSubtitle {
                            Layout.fillWidth: true
                            icon: icon.fromControlsIcon(row.icon)
                            title: row.text
                            subtitle: row.subtitle
                            selected: row.highlighted || row.down
                            font: row.font
                        }
                        Controls.Label {
                            visible: page.width > Kirigami.Units.gridUnit * 26
                            text: row.modelData.read_ms ? applicationWindow().when(row.modelData.read_ms) : ""
                            opacity: 0.7
                        }
                        Kirigami.Icon {
                            source: "media-playback-start"
                            implicitWidth: Kirigami.Units.iconSizes.smallMedium
                            implicitHeight: Kirigami.Units.iconSizes.smallMedium
                        }
                    }
                }
            }
        }

        Kirigami.PlaceholderMessage {
            Layout.fillWidth: true
            Layout.topMargin: Kirigami.Units.gridUnit * 2
            Layout.bottomMargin: Kirigami.Units.gridUnit
            visible: page.home !== null && page.recent.length === 0
            icon.name: "story-editor"
            text: "Nothing read yet"
            explanation: page.home !== null && page.home.novels > 0
                ? "Open a novel from your library to start reading. The ones you read last show up here."
                : "Add a novel by its URL to download and translate it."
            helpfulAction: page.home !== null && page.home.novels > 0 ? libraryAction : addAction
        }

        Kirigami.Heading {
            Layout.topMargin: Kirigami.Units.largeSpacing
            Layout.leftMargin: Kirigami.Units.largeSpacing
            level: 2
            text: "Quick Actions"
        }

        GridLayout {
            Layout.fillWidth: true
            Layout.leftMargin: Kirigami.Units.largeSpacing
            Layout.rightMargin: Kirigami.Units.largeSpacing
            Layout.bottomMargin: Kirigami.Units.largeSpacing
            columns: Math.max(1, Math.floor(width / (Kirigami.Units.gridUnit * 13)))
            columnSpacing: Kirigami.Units.largeSpacing
            rowSpacing: Kirigami.Units.largeSpacing

            Repeater {
                model: [
                    { action: addAction, detail: "Download and translate one by its URL" },
                    { action: libraryAction, detail: page.home === null ? ""
                        : page.home.novels === 1 ? "1 novel" : page.home.novels + " novels" },
                    { action: jobsAction, detail: page.describeJobs(),
                      warn: page.jobs !== null && (page.jobs.needs_review > 0 || page.jobs.failed > 0) }
                ]

                delegate: Kirigami.AbstractCard {
                    id: tile
                    required property var modelData

                    Layout.fillWidth: true
                    Layout.fillHeight: true
                    Layout.preferredWidth: Kirigami.Units.gridUnit * 13
                    showClickFeedback: true
                    onClicked: modelData.action.trigger()

                    contentItem: RowLayout {
                        spacing: Kirigami.Units.largeSpacing

                        Kirigami.Icon {
                            source: tile.modelData.action.icon.name
                            implicitWidth: Kirigami.Units.iconSizes.medium
                            implicitHeight: Kirigami.Units.iconSizes.medium
                        }
                        ColumnLayout {
                            Layout.fillWidth: true
                            spacing: 0
                            Controls.Label {
                                Layout.fillWidth: true
                                text: tile.modelData.action.text
                                font.bold: true
                                elide: Text.ElideRight
                            }
                            Controls.Label {
                                Layout.fillWidth: true
                                text: tile.modelData.detail
                                color: tile.modelData.warn ? Kirigami.Theme.neutralTextColor
                                                           : Kirigami.Theme.disabledTextColor
                                wrapMode: Text.Wrap
                                visible: text !== ""
                            }
                        }
                    }
                }
            }
        }
    }

    Kirigami.Action {
        id: addAction
        text: "Add Novel"
        icon.name: "list-add"
        onTriggered: applicationWindow().addJob()
    }
    Kirigami.Action {
        id: libraryAction
        text: "Browse Library"
        icon.name: "bookmarks"
        onTriggered: applicationWindow().showLibrary()
    }
    Kirigami.Action {
        id: jobsAction
        text: "Jobs"
        icon.name: "view-task"
        onTriggered: applicationWindow().showJobs()
    }
}
