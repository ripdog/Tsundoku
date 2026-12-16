import QtCore
import QtQuick
import QtQuick.Layouts
import QtQuick.Controls as Controls
import org.kde.kirigami as Kirigami
import org.kde.kirigami.delegates as Delegates
import nz.tsundoku.app

/// Reads one chapter, in translation or in the original, keeping the place
/// when flipping between them.
Kirigami.ScrollablePage {
    id: page

    required property string novelKey
    required property int number
    /// The translation shown; empty for the current one.
    property string translationId: ""
    /// Showing the original instead of the translation.
    property bool original: false
    property var view: null
    /// With no translation yet: what the job that makes one is doing ({ status, detail }),
    /// or null if there is no such job.
    property var coming: null

    readonly property bool hasTranslation: view !== null && view.paragraphs.length > 0
    readonly property bool showingOriginal: original || !hasTranslation
    readonly property var rows: view === null ? [] : (showingOriginal ? view.original : view.paragraphs)
    readonly property var colors: themes[prefs.theme] || themes.paper

    readonly property var themes: ({
        paper: { background: "#f7f3ea", text: "#2b2823", muted: "#7c7467", selection: "#e3c9a0" },
        sepia: { background: "#efe0c2", text: "#46351f", muted: "#86704f", selection: "#d6b582" },
        night: { background: "#17191a", text: "#d2cdc3", muted: "#8a857c", selection: "#4a4033" },
        system: {
            background: Kirigami.Theme.backgroundColor,
            text: Kirigami.Theme.textColor,
            muted: Kirigami.Theme.disabledTextColor,
            selection: Kirigami.Theme.highlightColor
        }
    })

    title: view ? view.novel_title : ""
    titleDelegate: RowLayout {
        Layout.fillWidth: true
        Layout.minimumWidth: 0
        Layout.maximumWidth: implicitWidth
        spacing: Kirigami.Units.smallSpacing

        Controls.ToolButton {
            readonly property bool shown: applicationWindow().pageStack.wideMode
            icon.name: "view-table-of-contents-ltr"
            text: (shown ? "Hide " : "Show ") + applicationWindow().readerSideName
            display: Controls.AbstractButton.IconOnly
            // A click must not leave Space pressing this instead of scrolling.
            focusPolicy: Qt.TabFocus
            onClicked: applicationWindow().toggleReaderSide()
            Controls.ToolTip.text: text + " (F9)"
            Controls.ToolTip.visible: hovered
            Controls.ToolTip.delay: Kirigami.Units.toolTipDelay
        }
        Kirigami.Heading {
            Layout.fillWidth: true
            Layout.minimumWidth: 0
            text: page.title
            textFormat: Text.PlainText
            maximumLineCount: 1
            elide: Text.ElideRight
        }
    }
    padding: 0
    leftPadding: 0
    rightPadding: 0
    topPadding: 0
    bottomPadding: 0
    background: Rectangle { color: page.colors.background }

    Settings {
        id: prefs
        category: "Reader"
        property string theme: "paper"
        property string fontFamily: ""
        property real fontSize: 20
        property real lineHeight: 1.7
        /// Column width in multiples of the font size.
        property real columnWidth: 34
        /// Look up the word under the pointer in original text.
        property bool dictionary: true
    }

    readonly property string fontFamily: prefs.fontFamily || Kirigami.Theme.defaultFont.family

    FontMetrics {
        id: textMetrics
        font.family: page.fontFamily
        font.pixelSize: prefs.fontSize
    }
    /// The height of a line of the chapter's text, which is laid out with the font's
    /// ascent and descent rounded up to whole pixels.
    readonly property real textLineHeight: (Math.ceil(textMetrics.ascent) + Math.ceil(textMetrics.descent))
                                           * prefs.lineHeight

    function escapeHtml(text) {
        return text.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;")
    }

    function styled(text) {
        return "<p style=\"line-height:" + Math.round(prefs.lineHeight * 100) + "%\">"
               + escapeHtml(text) + "</p>"
    }

    /// Loads a chapter. Resumes at the saved position if it is in this chapter.
    function load(chapter, translation) {
        dictionaryPopup.hide()
        const value = applicationWindow().unwrap(
            Backend.reader(novelKey, chapter, translation, original))
        if (value === null)
            return
        number = chapter
        view = value
        translationId = value.translation_id || ""
        coming = value.coming
        if (value.resume_row !== null)
            scrollSoon(value.resume_row, value.resume_fraction)
        else
            scrollSoon(0, 0)
        // So the scrolling keys work at once, whatever was clicked to get here.
        list.forceActiveFocus()
        // Reading the last translated chapter may start translating the next.
        applicationWindow().unwrap(Backend.chapterOpened(novelKey, chapter))
    }

    /// Shows the translation of an untranslated chapter once a job has made it.
    function checkForTranslation() {
        if (view === null || hasTranslation || !isCurrentPage)
            return
        const response = JSON.parse(Backend.reader(novelKey, number, "", original))
        if (!response.ok)
            return
        if (response.value.paragraphs.length > 0) {
            // Loading returns to the place saved here, in the translation.
            savePosition()
            load(number, "")
        } else {
            coming = response.value.coming
        }
    }
    onIsCurrentPageChanged: checkForTranslation()

    function goTo(chapter) {
        if (chapter === null || chapter === undefined)
            return
        savePosition()
        load(chapter, "")
    }

    /// The top visible row and how far through it the view is.
    function currentPosition() {
        const row = list.indexAt(list.width / 2, list.contentY + 1)
        if (row < 0)
            return { row: 0, fraction: 0 }
        const item = list.itemAtIndex(row)
        const fraction = item ? (list.contentY - item.y) / Math.max(1, item.height) : 0
        return { row: row, fraction: Math.max(0, Math.min(1, fraction)) }
    }

    function scrollTo(row, fraction) {
        if (row <= 0 && fraction <= 0) {
            list.positionViewAtBeginning()
            return
        }
        list.positionViewAtIndex(row, ListView.Beginning)
        const item = list.itemAtIndex(row)
        if (item)
            list.contentY = item.y + fraction * item.height
    }

    /// Stops the movement a key started, and going to a place.
    function stopGliding() {
        glide.stop()
        endHolder.stop()
        placeHolder.stop()
        pendingScroll = null
    }

    /// Stops any scrolling under way.
    function stopScrolling() {
        stopGliding()
        autoScroller.stop()
    }

    /// Goes to a place once the paragraphs shown are laid out.
    function scrollSoon(row, fraction) {
        stopScrolling()
        pendingScroll = { row: row, fraction: fraction }
        placeHolder.restart()
    }
    /// The place being gone to, or null.
    property var pendingScroll: null
    /// The place the view was last at.
    property var place: null

    /// Stays at the same place when a change of width gives the paragraphs new heights.
    function keepPlace() {
        const target = pendingScroll || place
        if (target !== null)
            scrollSoon(target.row, target.fraction)
    }

    /// Keeps `y` between the top and the bottom of the chapter.
    function clampY(y) {
        const bottom = list.originY + list.contentHeight - list.height
        return Math.max(list.originY, Math.min(bottom, y))
    }

    /// Scrolls smoothly by `delta` pixels. Further presses in the same direction
    /// add to what is left of the movement.
    function scrollBy(delta) {
        const left = glide.running ? glide.to - list.contentY : 0
        const from = left * delta > 0 ? glide.to : list.contentY
        stopGliding()
        glide.from = list.contentY
        glide.to = clampY(from + delta)
        glide.start()
    }

    /// Handles the keys that scroll. Returns whether `event` was one.
    function scrollKey(event) {
        const modifiers = event.modifiers & ~Qt.KeypadModifier
        const space = event.key === Qt.Key_Space
        if (modifiers !== Qt.NoModifier && !(space && modifiers === Qt.ShiftModifier))
            return false
        const line = textLineHeight
        const step = line * Qt.styleHints.wheelScrollLines
        // Two lines stay in view, to keep the reader's place.
        const screen = Math.max(list.height / 2, list.height - line * 2)
        switch (event.key) {
        case Qt.Key_Up: scrollBy(-step); break
        case Qt.Key_Down: scrollBy(step); break
        case Qt.Key_PageUp: scrollBy(-screen); break
        case Qt.Key_PageDown: scrollBy(screen); break
        case Qt.Key_Space: scrollBy(modifiers === Qt.ShiftModifier ? -screen : screen); break
        case Qt.Key_Home: stopGliding(); list.positionViewAtBeginning(); break
        case Qt.Key_End: stopGliding(); endHolder.restart(); break
        default: return false
        }
        return true
    }

    function savePosition() {
        if (view === null || rows.length === 0)
            return
        const position = pendingScroll || currentPosition()
        Backend.savePosition(novelKey, number, translationId, showingOriginal,
                             position.row, position.fraction)
    }

    function flipLanguage() {
        if (!hasTranslation) {
            applicationWindow().showPassiveNotification("This chapter has no translation yet")
            return
        }
        const position = pendingScroll || currentPosition()
        const target = applicationWindow().unwrap(Backend.flip(
            novelKey, number, translationId, showingOriginal, position.row, position.fraction))
        original = !original
        if (target !== null)
            scrollSoon(target.row, target.fraction)
    }

    function enqueueChapter(retranslate) {
        if (!view.novel_url)
            return
        const request = { url: view.novel_url, start: number, end: number,
                          scout: false, retranslate: retranslate }
        if (applicationWindow().unwrap(Backend.enqueue(JSON.stringify(request))) !== null)
            applicationWindow().showPassiveNotification("Added to the job queue")
    }

    Component.onCompleted: load(number, "")
    Component.onDestruction: savePosition()

    Timer {
        id: saveTimer
        interval: 1000
        onTriggered: page.savePosition()
    }

    Timer {
        id: translationTimer
        interval: 1000
        onTriggered: page.checkForTranslation()
    }

    Connections {
        target: Backend
        enabled: page.view !== null && !page.hasTranslation
        function onQueueChanged() { if (!translationTimer.running) translationTimer.start() }
        function onLibraryChanged() { if (!translationTimer.running) translationTimer.start() }
    }

    actions: [
        Kirigami.Action {
            text: "Previous"
            icon.name: "go-previous"
            enabled: page.view !== null && page.view.previous !== null
            shortcut: "Ctrl+PgUp"
            displayHint: Kirigami.DisplayHint.IconOnly
            onTriggered: page.goTo(page.view.previous)
        },
        Kirigami.Action {
            text: page.showingOriginal ? "Translation" : "Original"
            icon.name: "languages"
            checkable: true
            checked: page.showingOriginal
            enabled: page.hasTranslation
            shortcut: "O"
            tooltip: "Switch languages at the same place (O)"
            onTriggered: {
                // Keep the check state driven by the binding, not the click.
                checked = Qt.binding(() => page.showingOriginal)
                page.flipLanguage()
            }
        },
        Kirigami.Action {
            text: "Next"
            icon.name: "go-next"
            enabled: page.view !== null && page.view.next !== null
            shortcut: "Ctrl+PgDown"
            displayHint: Kirigami.DisplayHint.IconOnly
            onTriggered: page.goTo(page.view.next)
        },
        Kirigami.Action {
            text: "Text Settings"
            icon.name: "preferences-desktop-font"
            displayHint: Kirigami.DisplayHint.IconOnly
            onTriggered: textDialog.open()
        },
        Kirigami.Action {
            text: "Translations…"
            icon.name: "view-list-details"
            enabled: page.view !== null && page.view.translations.length > 1
            displayHint: Kirigami.DisplayHint.AlwaysHide
            onTriggered: translationsDialog.open()
        },
        Kirigami.Action {
            text: "Names…"
            icon.name: "im-user"
            displayHint: Kirigami.DisplayHint.AlwaysHide
            onTriggered: namesDialog.open()
        },
        Kirigami.Action {
            text: "Translate This Chapter Again"
            icon.name: "view-refresh"
            enabled: page.hasTranslation && page.view !== null && !!page.view.novel_url
            displayHint: Kirigami.DisplayHint.AlwaysHide
            onTriggered: page.enqueueChapter(true)
        }
    ]

    ListView {
        id: list
        model: page.rows
        spacing: 0
        reuseItems: false
        onContentYChanged: {
            if (page.pendingScroll === null)
                page.place = page.currentPosition()
            saveTimer.restart()
            dictionaryPopup.hide()
        }

        // These come before the list's own keys, which move between rows.
        Keys.onPressed: event => {
            const wasAutoScrolling = autoScroller.active
            autoScroller.stop()
            if (event.key === Qt.Key_Escape && dictionaryPopup.visible) {
                dictionaryPopup.hide()
                event.accepted = true
                return
            }
            event.accepted = page.scrollKey(event)
                             || (wasAutoScrolling && event.key === Qt.Key_Escape)
        }

        NumberAnimation {
            id: glide
            target: list
            property: "contentY"
            duration: Kirigami.Units.longDuration
            easing.type: Easing.OutCubic
        }

        // Paragraphs get their real height only once they are shown, which pushes
        // the end further away; this stays at it until they have.
        FrameAnimation {
            id: endHolder
            onTriggered: {
                list.positionViewAtEnd()
                if (currentFrame >= 10)
                    stop()
            }
        }

        // Paragraphs also move as they get their real height, so this goes to the
        // place again until they have.
        FrameAnimation {
            id: placeHolder
            onTriggered: {
                page.scrollTo(page.pendingScroll.row, page.pendingScroll.fraction)
                if (currentFrame >= 5) {
                    page.place = page.pendingScroll
                    page.stopGliding()
                }
            }
        }

        LineWheelHandler {
            flickable: list
            lineHeight: page.textLineHeight
        }

        AutoScroller {
            id: autoScroller
            flickable: list
            onStarted: {
                page.stopGliding()
                if (!list.activeFocus)
                    list.forceActiveFocus()
            }
            onWheelTurned: page.stopGliding()
            onScrolled: delta => list.contentY = page.clampY(list.contentY + delta)
        }

        readonly property real columnWidth: Math.min(width - Kirigami.Units.gridUnit * 4,
                                                     prefs.fontSize * prefs.columnWidth)
        onColumnWidthChanged: page.keepPlace()

        header: ColumnLayout {
            width: list.width
            spacing: Kirigami.Units.smallSpacing

            // The header lies above row 0, at negative positions, and grows upwards as
            // the message below opens; a view at the top goes along to keep it in sight.
            property real lastHeight: 0
            onHeightChanged: {
                if (Math.abs(list.contentY + lastHeight) < 2)
                    Qt.callLater(list.positionViewAtBeginning)
                lastHeight = height
            }

            Kirigami.InlineMessage {
                Layout.alignment: Qt.AlignHCenter
                Layout.preferredWidth: list.columnWidth
                Layout.topMargin: Kirigami.Units.largeSpacing
                visible: page.view !== null && !page.hasTranslation
                type: Kirigami.MessageType.Information
                text: page.coming !== null
                      ? page.coming.status + " · " + page.coming.detail
                        + "\nThe translation will appear here when it is ready."
                      : "This chapter is not translated yet."
                actions: [
                    Kirigami.Action {
                        text: "Translate"
                        icon.name: "languages"
                        visible: page.coming === null
                        enabled: page.view !== null && !!page.view.novel_url
                        onTriggered: page.enqueueChapter(false)
                    }
                ]
            }

            Controls.Label {
                Layout.alignment: Qt.AlignHCenter
                Layout.preferredWidth: list.columnWidth
                Layout.topMargin: Kirigami.Units.gridUnit * 2
                text: page.view === null ? ""
                      : "Chapter " + page.number
                        + (page.showingOriginal || page.view.translations.length < 2 ? ""
                           : " · " + (page.view.translations.find(t => t.shown) || {}).model)
                color: page.colors.muted
                font.family: page.fontFamily
                font.pixelSize: prefs.fontSize * 0.75
                font.capitalization: Font.AllUppercase
                font.letterSpacing: 1
            }
            TextEdit {
                id: heading
                Layout.alignment: Qt.AlignHCenter
                Layout.preferredWidth: list.columnWidth
                Layout.bottomMargin: Kirigami.Units.gridUnit * 1.5
                readOnly: true
                selectByMouse: true
                wrapMode: TextEdit.Wrap
                text: page.view === null ? ""
                      : (page.showingOriginal ? page.view.title
                         : (page.view.translated_title || page.view.title))
                color: page.colors.text
                selectionColor: page.colors.selection
                selectedTextColor: page.colors.text
                font.family: page.fontFamily
                font.pixelSize: prefs.fontSize * 1.5
                font.weight: Font.DemiBold

                DictionaryHover {
                    enabled: prefs.dictionary && page.showingOriginal
                    edit: heading
                    popup: dictionaryPopup
                }
            }
        }

        delegate: Item {
            id: paragraph
            required property var modelData
            required property int index
            property bool expanded: false

            width: ListView.view.width
            implicitHeight: column.implicitHeight + prefs.fontSize * 0.7

            HoverHandler { id: hover }

            Controls.ToolButton {
                anchors.right: column.left
                anchors.rightMargin: Kirigami.Units.smallSpacing
                anchors.top: column.top
                visible: !page.showingOriginal && (hover.hovered || paragraph.expanded)
                // A click must not leave Space toggling this instead of scrolling.
                focusPolicy: Qt.TabFocus
                text: "原"
                checkable: true
                checked: paragraph.expanded
                onToggled: paragraph.expanded = checked
                Controls.ToolTip.text: "Show the original of this paragraph"
                Controls.ToolTip.visible: hovered
                Controls.ToolTip.delay: Kirigami.Units.toolTipDelay
            }

            ColumnLayout {
                id: column
                width: list.columnWidth
                anchors.horizontalCenter: parent.horizontalCenter
                spacing: prefs.fontSize * 0.3

                TextEdit {
                    id: mainText
                    Layout.fillWidth: true
                    readOnly: true
                    selectByMouse: true
                    wrapMode: TextEdit.Wrap
                    textFormat: TextEdit.RichText
                    text: page.styled(paragraph.modelData.text)
                    color: page.colors.text
                    selectionColor: page.colors.selection
                    selectedTextColor: page.colors.text
                    font.family: page.fontFamily
                    font.pixelSize: prefs.fontSize

                    DictionaryHover {
                        enabled: prefs.dictionary && page.showingOriginal
                        edit: mainText
                        popup: dictionaryPopup
                    }
                }

                TextEdit {
                    id: originalText
                    Layout.fillWidth: true
                    visible: paragraph.expanded && !page.showingOriginal
                    readOnly: true
                    selectByMouse: true
                    wrapMode: TextEdit.Wrap
                    textFormat: TextEdit.RichText
                    text: visible ? page.styled((paragraph.modelData.original || []).join("\n")) : ""
                    color: page.colors.muted
                    selectionColor: page.colors.selection
                    selectedTextColor: page.colors.text
                    font.family: page.fontFamily
                    font.pixelSize: prefs.fontSize * 0.9

                    DictionaryHover {
                        enabled: prefs.dictionary
                        edit: originalText
                        popup: dictionaryPopup
                    }
                }
            }
        }

        footer: RowLayout {
            width: list.width
            height: Kirigami.Units.gridUnit * 6
            Item { Layout.fillWidth: true }
            Controls.Button {
                text: "Previous Chapter"
                icon.name: "go-previous"
                visible: page.view !== null && page.view.previous !== null
                focusPolicy: Qt.TabFocus
                onClicked: {
                    // Space scrolls the new chapter instead of pressing this again.
                    focus = false
                    page.goTo(page.view.previous)
                }
            }
            Controls.Button {
                text: "Next Chapter"
                icon.name: "go-next"
                visible: page.view !== null && page.view.next !== null
                focusPolicy: Qt.TabFocus
                onClicked: {
                    // Space scrolls the new chapter instead of pressing this again.
                    focus = false
                    page.goTo(page.view.next)
                }
            }
            Item { Layout.fillWidth: true }
        }
    }

    DictionaryPopup {
        id: dictionaryPopup
        parent: page
        onDeclined: {
            prefs.dictionary = false
            applicationWindow().showPassiveNotification("You can turn the dictionary on in Text Settings")
        }
    }

    NamesDialog {
        id: namesDialog
        novelKey: page.novelKey
    }

    Kirigami.Dialog {
        id: translationsDialog
        title: "Translations"
        preferredWidth: Kirigami.Units.gridUnit * 24
        standardButtons: Kirigami.Dialog.Close

        ColumnLayout {
            spacing: 0
            Controls.Label {
                Layout.fillWidth: true
                Layout.margins: Kirigami.Units.largeSpacing
                wrapMode: Text.Wrap
                opacity: 0.8
                text: "The chosen translation is shown on every device from now on."
            }
            Repeater {
                model: page.view ? page.view.translations : []
                delegate: Delegates.RadioSubtitleDelegate {
                    required property var modelData
                    Layout.fillWidth: true
                    text: modelData.model
                    subtitle: new Date(modelData.created_ms).toLocaleString(Qt.locale(), Locale.ShortFormat)
                    checked: modelData.shown
                    onClicked: {
                        if (applicationWindow().unwrap(
                                Backend.preferTranslation(page.novelKey, page.number, modelData.id)) !== null) {
                            translationsDialog.close()
                            page.load(page.number, "")
                        }
                    }
                }
            }
        }
    }

    Kirigami.Dialog {
        id: textDialog
        title: "Text Settings"
        preferredWidth: Kirigami.Units.gridUnit * 24
        standardButtons: Kirigami.Dialog.Close

        Kirigami.FormLayout {
            Controls.ComboBox {
                Kirigami.FormData.label: "Theme:"
                model: [
                    { value: "paper", text: "Paper" },
                    { value: "sepia", text: "Sepia" },
                    { value: "night", text: "Night" },
                    { value: "system", text: "System colours" }
                ]
                textRole: "text"
                valueRole: "value"
                currentIndex: Math.max(0, indexOfValue(prefs.theme))
                onActivated: prefs.theme = currentValue
            }
            Controls.ComboBox {
                Kirigami.FormData.label: "Font:"
                model: ["Default"].concat(Qt.fontFamilies())
                currentIndex: prefs.fontFamily === "" ? 0 : Math.max(0, find(prefs.fontFamily))
                onActivated: prefs.fontFamily = currentIndex === 0 ? "" : currentText
            }
            Controls.SpinBox {
                Kirigami.FormData.label: "Size:"
                from: 10
                to: 48
                value: prefs.fontSize
                onValueModified: prefs.fontSize = value
            }
            Controls.Slider {
                Kirigami.FormData.label: "Line spacing:"
                from: 1.0
                to: 2.4
                stepSize: 0.1
                value: prefs.lineHeight
                onMoved: prefs.lineHeight = value
            }
            Controls.Slider {
                Kirigami.FormData.label: "Column width:"
                from: 20
                to: 60
                stepSize: 1
                value: prefs.columnWidth
                onMoved: prefs.columnWidth = value
            }
            Controls.CheckBox {
                Kirigami.FormData.label: "Dictionary:"
                text: "Look up Japanese words under the pointer"
                checked: prefs.dictionary
                onToggled: prefs.dictionary = checked
            }
        }
    }
}
