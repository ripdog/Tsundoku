import QtCore
import QtQuick
import QtQuick.Controls as Controls
import org.kde.kirigami as Kirigami
import nz.tsundoku.app

Kirigami.ApplicationWindow {
    id: root
    title: "Tsundoku"
    // Read once, not bound: the window's size is the user's to change from here on.
    width: windowState.value("width", 1100)
    height: windowState.value("height", 760)
    visibility: windowState.value("maximized", false).toString() === "true"
                ? Window.Maximized : Window.AutomaticVisibility
    minimumWidth: Kirigami.Units.gridUnit * 22

    // The width of every page but the last, when there is room for two.
    readonly property int columnWidth: Kirigami.Units.gridUnit * 20
    // Kirigami goes by defaultColumnWidth, which changes below.
    wideScreen: width >= columnWidth + globalDrawer.width

    Settings {
        id: windowState
        category: "Window"
        // Also "width", "height" and "maximized"; see saveWindowSize().
        property bool chapterListHidden: false
        property bool navigationCollapsed: false
    }

    /// Remembers the window's size, or that it is maximized. The size it had before
    /// it was maximized is kept.
    function saveWindowSize() {
        if (visibility === Window.Windowed) {
            windowState.setValue("width", width)
            windowState.setValue("height", height)
        }
        if (visibility === Window.Windowed || visibility === Window.Maximized)
            windowState.setValue("maximized", visibility === Window.Maximized)
    }
    onWidthChanged: windowSizeTimer.restart()
    onHeightChanged: windowSizeTimer.restart()
    onVisibilityChanged: windowSizeTimer.restart()
    onClosing: {
        // A size from before the timer ran out; once closed there is none to save.
        if (windowSizeTimer.running)
            saveWindowSize()
        windowSizeTimer.stop()
    }

    // Waits for a resize to end, and for size and visibility to agree.
    Timer {
        id: windowSizeTimer
        interval: 500
        onTriggered: root.saveWindowSize()
    }

    /// Whether a library is open. Until then, only the page about it is shown.
    readonly property bool started: Backend.startupError === "" && Backend.libraryMissing === ""
    onStartedChanged: if (started) showHome()

    /// The drawer section on show: home, library, jobs, sync or settings.
    property string section: started ? "home" : ""

    /// Parses a backend response; shows its error and returns null on failure.
    function unwrap(json) {
        const response = JSON.parse(json)
        if (!response.ok) {
            showPassiveNotification(response.error, "long")
            return null
        }
        return response.value
    }

    function showHome() {
        section = "home"
        pageStack.clear()
        pageStack.push(homePage)
    }

    function showLibrary() {
        section = "library"
        pageStack.clear()
        pageStack.push(libraryPage)
    }

    function showJobs() {
        section = "jobs"
        pageStack.clear()
        pageStack.push(jobsPage)
    }

    function showSync() {
        section = "sync"
        pageStack.clear()
        pageStack.push(syncPage)
    }

    function showSettings() {
        section = "settings"
        pageStack.clear()
        pageStack.push(settingsPage)
    }

    function openNovel(key) {
        pageStack.push(novelPage, { novelKey: key })
    }

    /// Opens a chapter; `original` starts in the original language.
    function openReader(key, number, original) {
        pageStack.push(readerPage, { novelKey: key, number: number, original: !!original })
    }

    /// Opens a novel from the library: its chapter list, or with only one chapter,
    /// that chapter (the chapter list is still in the novel's menu).
    function openStory(novel) {
        if (novel.chapters === 1 && novel.resume_chapter !== null)
            openReader(novel.key, novel.resume_chapter)
        else
            openNovel(novel.key)
    }

    /// Opens the reader where the novel was left off, or at its first chapter, with the
    /// chapter list (if there is more than one chapter) in place of the library.
    function continueReading(novel) {
        if (novel.resume_chapter === null)
            return
        // Replaces whatever was open beside the library.
        pageStack.currentIndex = 0
        if (novel.chapters > 1)
            openNovel(novel.key)
        openReader(novel.key, novel.resume_chapter)
    }

    /// Queues a job for the chapters of a novel not yet in the library.
    function getNewChapters(url) {
        if (unwrap(Backend.enqueue(JSON.stringify({ url: url }))) !== null)
            showPassiveNotification("Added to the job queue")
    }

    /// The reader, when it is open; it is always the last page.
    readonly property ReaderPage reader: pageStack.lastItem as ReaderPage
    readonly property bool reading: reader !== null && pageStack.currentItem === reader
    /// Whether the window has room for another page beside the reader.
    readonly property bool roomForTwo: pageStack.width >= columnWidth * 2
    /// What the page beside the reader is called.
    readonly property string readerSideName:
        reader !== null && pageStack.depth > 2 ? "Chapter List"
        : section === "home" ? "Home" : "Library"

    /// Shows or hides the page beside the reader. Without room for both, switches
    /// between the two.
    function toggleReaderSide() {
        if (reader === null)
            return
        if (!roomForTwo) {
            pageStack.currentIndex = pageStack.depth - (reading ? 2 : 1)
            return
        }
        const hide = pageStack.wideMode
        windowState.chapterListHidden = hide
        if (hide)
            pageStack.currentIndex = pageStack.depth - 1
    }

    /// Shrinks the navigation sidebar to its icons, or back; in a narrow window, opens
    /// or closes it.
    function toggleNavigation() {
        if (globalDrawer.modal)
            globalDrawer.drawerOpen = !globalDrawer.drawerOpen
        else
            globalDrawer.collapsed = !globalDrawer.collapsed
    }

    Shortcut {
        sequence: "F9"
        enabled: root.reader !== null
        onActivated: root.toggleReaderSide()
    }
    Shortcut {
        sequence: "Shift+F9"
        onActivated: root.toggleNavigation()
    }

    function copyText(text, what) {
        Backend.copyText(text)
        showPassiveNotification(what + " copied")
    }

    /// "today 14:05", or a date.
    function when(ms) {
        const date = new Date(ms)
        return new Date().toDateString() === date.toDateString()
            ? "today " + date.toLocaleTimeString(Qt.locale(), Locale.ShortFormat)
            : date.toLocaleDateString(Qt.locale(), Locale.ShortFormat)
    }

    function siteName(site) {
        return ({ syosetu: "Syosetu", kakuyomu: "Kakuyomu", pixiv: "Pixiv", novelpia: "Novelpia" })[site] || site
    }

    function reviewNames(jobId) {
        pageStack.push(nameReviewPage, { jobId: jobId })
    }

    /// Opens the add-job dialog, optionally for a known novel to translate again,
    /// and optionally for chapters `from` to `to` only. `scoutLimit` is the novel's.
    function addJob(url, retranslate, from, to, scoutLimit) {
        addJobDialog.open(url || "", !!retranslate, from || 0, to || 0, scoutLimit || 0)
    }

    globalDrawer: Kirigami.GlobalDrawer {
        isMenu: false
        modal: !root.wideScreen
        collapsible: true
        collapsed: windowState.navigationCollapsed
        onCollapsedChanged: {
            if (!modal && collapsible)
                windowState.navigationCollapsed = collapsed
        }
        onModalChanged: {
            // Kirigami closes it in a narrow window, for good, and turns collapsing off.
            if (!modal) {
                drawerOpen = true
                collapsible = true
                collapsed = Qt.binding(() => windowState.navigationCollapsed)
            }
        }
        showHeaderWhenCollapsed: true
        // Nothing to show until a library is open.
        enabled: root.started
        actions: [
            Kirigami.Action {
                text: "Home"
                checkable: true
                checked: root.section === "home"
                icon.name: "go-home"
                onTriggered: root.showHome()
            },
            Kirigami.Action {
                text: "Library"
                checkable: true
                checked: root.section === "library"
                icon.name: "bookmarks"
                onTriggered: root.showLibrary()
            },
            Kirigami.Action {
                text: "Jobs"
                checkable: true
                checked: root.section === "jobs"
                icon.name: "view-task"
                onTriggered: root.showJobs()
            },
            Kirigami.Action {
                text: "Sync"
                icon.name: "folder-sync"
                checkable: true
                checked: root.section === "sync"
                onTriggered: root.showSync()
            },
            Kirigami.Action {
                text: "Settings"
                checkable: true
                checked: root.section === "settings"
                icon.name: "settings-configure"
                onTriggered: root.showSettings()
            }
        ]
    }

    pageStack.initialPage: started ? homePage
        : Backend.libraryMissing !== "" ? libraryMissingPage : errorPage
    pageStack.globalToolBar.style: Kirigami.ApplicationHeaderStyle.ToolBar
    // The reader has its own button for the page beside it: Kirigami's arrows would
    // look the same as the ones that change chapter.
    pageStack.globalToolBar.showNavigationButtons: reading
        && (!roomForTwo || windowState.chapterListHidden)
        ? Kirigami.ApplicationHeaderStyle.NoNavigationButtons
        : Kirigami.ApplicationHeaderStyle.ShowBackButton
    // Kirigami shows one page at a time when two of this width don't fit.
    pageStack.defaultColumnWidth: reading && windowState.chapterListHidden
        ? Math.max(columnWidth, pageStack.width) : columnWidth

    Component {
        id: errorPage
        Kirigami.Page {
            title: "Tsundoku"
            Kirigami.PlaceholderMessage {
                anchors.centerIn: parent
                width: parent.width - Kirigami.Units.gridUnit * 4
                icon.name: "dialog-error"
                text: "Tsundoku could not start"
                explanation: Backend.startupError
            }
        }
    }

    Component { id: homePage; HomePage {} }
    Component { id: libraryPage; LibraryPage {} }
    Component { id: libraryMissingPage; LibraryMissingPage {} }
    Component { id: novelPage; NovelPage {} }
    Component { id: readerPage; ReaderPage {} }
    Component { id: jobsPage; JobsPage {} }
    Component { id: nameReviewPage; NameReviewPage {} }
    Component { id: settingsPage; SettingsPage {} }
    Component { id: syncPage; SyncPage {} }

    AddJobDialog {
        id: addJobDialog
    }

    // Development aid: TSUNDOKU_SNAPSHOT=<file> saves an image of the window
    // and quits; TSUNDOKU_SNAPSHOT_PAGE picks what to show first, or without a
    // library, which button of the missing-library page to press.
    Timer {
        id: snapshotTimer
        interval: 1500
        onTriggered: {
            Backend.snapshot(root)
            Qt.quit()
        }
    }

    Connections {
        id: reviewWatch
        target: Backend
        enabled: false
        function onQueueChanged() {
            const jobs = root.unwrap(Backend.jobs()) || []
            const waiting = jobs.find(job => job.state === "needs_review" && job.status.review_file)
            if (waiting === undefined)
                return
            reviewWatch.enabled = false
            root.reviewNames(waiting.id)
            snapshotTimer.start()
        }
    }

    Connections {
        id: workingWatch
        target: Backend
        enabled: false
        function onQueueChanged() { workingWatch.check() }
        function check() {
            const jobs = root.unwrap(Backend.jobs()) || []
            if (!jobs.some(job => job.status.progress > 0 && Object.keys(job.status.workers).length > 0))
                return
            workingWatch.enabled = false
            snapshotTimer.start()
        }
    }

    Component.onCompleted: {
        if (Backend.snapshotPath === "")
            return
        const page = Backend.snapshotPage
        // Answers the missing-library page: search, move or new.
        if (!started && ["search", "move", "new"].includes(page)) {
            unwrap(Backend.openLibrary(page, ""))
            snapshotTimer.start()
            return
        }
        const novels = page === "" ? [] : (unwrap(Backend.novels("added")) || [])
        if (page === "library") {
            showLibrary()
        } else if (page === "jobs") {
            showJobs()
        } else if (page === "settings" || page === "prompts") {
            showSettings()
            if (page === "prompts")
                Qt.callLater(() => pageStack.currentItem.showPrompts())
        } else if (page === "sync") {
            showSync()
        } else if (page === "review") {
            // Waits for a job to stop for name review, then shows it.
            showJobs()
            reviewWatch.enabled = true
            return
        } else if (page === "working") {
            // Waits for a job's workers to be busy, then shows it.
            showJobs()
            workingWatch.enabled = true
            return
        } else if (page === "add") {
            addJob("https://ncode.syosetu.com/n1234ab/")
        } else if (page === "library-menu" && novels.length > 0) {
            showLibrary()
            Qt.callLater(() => pageStack.currentItem.showMenu(0))
        } else if ((page === "novel" || page === "names" || page === "chapter-menu") && novels.length > 0) {
            const many = novels.find(novel => novel.chapters > 1) || novels[0]
            openNovel(many.key)
            if (page === "names")
                Qt.callLater(() => pageStack.currentItem.showNames())
            else if (page === "chapter-menu")
                Qt.callLater(() => pageStack.currentItem.showChapterMenu(1))
        } else if ((page === "reader" || page === "original") && novels.length > 0) {
            openNovel(novels[0].key)
            openReader(novels[0].key, 1)
            if (page === "original")
                Qt.callLater(() => pageStack.currentItem.flipLanguage())
        }
        snapshotTimer.start()
    }
}
