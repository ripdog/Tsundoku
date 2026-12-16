import QtQuick
import QtQuick.Controls as Controls
import org.kde.kirigami as Kirigami
import nz.tsundoku.app

/// What can be done with a novel: the library's right-click (or press-and-hold) menu.
Controls.Menu {
    id: menu

    /// A NovelView.
    property var novel: null
    readonly property bool hasChapters: novel !== null && novel.resume_chapter !== null
    readonly property bool hasSource: novel !== null && !!novel.source_url

    /// Asks for the novel's names to be shown.
    signal namesRequested(string novelKey)

    function show(novel) {
        menu.novel = novel
        popup()
    }

    Controls.Action {
        text: menu.novel && menu.novel.position
            ? "Continue Reading (Chapter " + menu.novel.resume_chapter + ")"
            : "Start Reading"
        icon.name: "media-playback-start"
        enabled: menu.hasChapters
        onTriggered: applicationWindow().continueReading(menu.novel)
    }
    Controls.Action {
        text: "Chapters"
        icon.name: "view-list-details"
        onTriggered: applicationWindow().openNovel(menu.novel.key)
    }
    Controls.MenuSeparator {}
    Controls.Action {
        text: "Get New Chapters"
        icon.name: "download"
        enabled: menu.hasSource
        onTriggered: applicationWindow().getNewChapters(menu.novel.source_url)
    }
    Controls.Action {
        text: "Translate Again…"
        icon.name: "view-refresh"
        enabled: menu.hasSource
        onTriggered: applicationWindow().addJob(menu.novel.source_url, true, 0, 0,
                                                menu.novel.scout_limit)
    }
    Controls.Action {
        text: "Names…"
        icon.name: "im-user"
        onTriggered: menu.namesRequested(menu.novel.key)
    }
    Controls.MenuSeparator {}
    Controls.Action {
        text: "Open on " + (menu.novel ? applicationWindow().siteName(menu.novel.site) : "Site")
        icon.name: "internet-services"
        enabled: menu.hasSource
        onTriggered: Qt.openUrlExternally(menu.novel.source_url)
    }
    Controls.Action {
        text: "Copy Link"
        icon.name: "edit-copy"
        enabled: menu.hasSource
        onTriggered: applicationWindow().copyText(menu.novel.source_url, "Link")
    }
}
