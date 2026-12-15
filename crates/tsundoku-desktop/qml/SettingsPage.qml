import QtQuick
import QtQuick.Layouts
import QtQuick.Controls as Controls
import org.kde.kirigami as Kirigami
import nz.tsundoku.app

/// Edits the shared configuration file. Changes apply to the next job.
Kirigami.ScrollablePage {
    id: page
    title: "Settings"

    property var config: null
    property var info: null
    property var notes: []
    /// What Backend.dictionary() says.
    property var dictionary: null
    property bool dirty: false

    function reload() {
        const value = applicationWindow().unwrap(Backend.settings())
        if (value === null)
            return
        info = value
        config = value.config
        dirty = false
    }

    /// Sets a field by dotted path, e.g. "translation.workers".
    function set(path, value) {
        const keys = path.split(".")
        let target = config
        for (let i = 0; i < keys.length - 1; i++)
            target = target[keys[i]]
        target[keys[keys.length - 1]] = value
        dirty = true
    }

    /// Scrolls to the prompts (for snapshots).
    function showPrompts() {
        promptsScroll.start()
    }

    Timer {
        id: promptsScroll
        // Once the form has laid itself out.
        interval: 500
        onTriggered: page.flickable.contentY = promptsSection.mapToItem(page.flickable.contentItem, 0, 0).y
    }

    function save() {
        const value = applicationWindow().unwrap(Backend.saveSettings(JSON.stringify(config)))
        if (value === null)
            return
        notes = value
        dirty = false
        applicationWindow().showPassiveNotification("Settings saved")
    }

    actions: [
        Kirigami.Action {
            text: "Save"
            icon.name: "document-save"
            enabled: page.dirty
            onTriggered: page.save()
        },
        Kirigami.Action {
            text: "Revert"
            icon.name: "edit-undo"
            enabled: page.dirty
            onTriggered: page.reload()
        }
    ]

    function reloadDictionary() {
        dictionary = applicationWindow().unwrap(Backend.dictionary())
    }

    Component.onCompleted: {
        reload()
        reloadDictionary()
    }

    Connections {
        target: Backend
        function onDictionaryChanged() { page.reloadDictionary() }
    }

    /// A prompt, editable, with a way back to the built-in one.
    component PromptField: ColumnLayout {
        id: field
        /// The key under `prompts`.
        required property string key

        Layout.fillWidth: true
        spacing: Kirigami.Units.smallSpacing

        readonly property string builtIn: page.info ? page.info.default_prompts[key] : ""

        Controls.TextArea {
            id: area
            Layout.fillWidth: true
            // Otherwise its implicit width is the whole prompt on one line, which widens the form.
            implicitWidth: Kirigami.Units.gridUnit * 24
            Layout.minimumHeight: Kirigami.Units.gridUnit * 6
            wrapMode: TextEdit.Wrap
            text: page.config ? page.config.prompts[field.key] : ""
            onTextChanged: if (activeFocus) page.set("prompts." + field.key, text)
        }
        Controls.Button {
            text: "Reset to Default"
            icon.name: "edit-reset"
            enabled: page.config !== null && area.text !== field.builtIn
            onClicked: {
                page.set("prompts." + field.key, field.builtIn)
                // The fields read `config`; hand it back so they show the change.
                const config = page.config
                page.config = null
                page.config = config
            }
        }
    }

    Connections {
        target: Backend
        // Another device changed shared settings; show them unless mid-edit.
        function onSettingsChanged() {
            if (!page.dirty)
                page.reload()
        }
    }

    ColumnLayout {
        spacing: Kirigami.Units.largeSpacing

        Repeater {
            model: page.notes
            delegate: Kirigami.InlineMessage {
                required property string modelData
                Layout.fillWidth: true
                visible: true
                type: Kirigami.MessageType.Warning
                text: modelData
            }
        }

        Kirigami.FormLayout {
            Layout.fillWidth: true
            visible: page.config !== null

            Kirigami.Separator {
                Kirigami.FormData.isSection: true
                Kirigami.FormData.label: "Translation model"
            }
            Controls.TextField {
                Kirigami.FormData.label: "API address:"
                Layout.fillWidth: true
                text: page.config ? page.config.api.base_url : ""
                onTextEdited: page.set("api.base_url", text)
            }
            Controls.TextField {
                Kirigami.FormData.label: "Model:"
                Layout.fillWidth: true
                text: page.config ? page.config.api.model : ""
                onTextEdited: page.set("api.model", text)
            }
            Kirigami.PasswordField {
                Kirigami.FormData.label: "API key:"
                Layout.fillWidth: true
                text: page.config ? page.config.api.key : ""
                onTextEdited: page.set("api.key", text)
            }

            Kirigami.Separator {
                Kirigami.FormData.isSection: true
                Kirigami.FormData.label: "Name scouting model"
            }
            Controls.CheckBox {
                id: separateScout
                text: "Use a different model to find names"
                checked: page.config !== null && page.config.scout_api !== null
                onToggled: {
                    page.set("scout_api", checked ? Object.assign({}, page.config.api) : null)
                    page.config = page.config
                }
            }
            Controls.TextField {
                Kirigami.FormData.label: "API address:"
                Layout.fillWidth: true
                visible: separateScout.checked
                text: page.config && page.config.scout_api ? page.config.scout_api.base_url : ""
                onTextEdited: page.set("scout_api.base_url", text)
            }
            Controls.TextField {
                Kirigami.FormData.label: "Model:"
                Layout.fillWidth: true
                visible: separateScout.checked
                text: page.config && page.config.scout_api ? page.config.scout_api.model : ""
                onTextEdited: page.set("scout_api.model", text)
            }
            Kirigami.PasswordField {
                Kirigami.FormData.label: "API key:"
                Layout.fillWidth: true
                visible: separateScout.checked
                text: page.config && page.config.scout_api ? page.config.scout_api.key : ""
                onTextEdited: page.set("scout_api.key", text)
            }

            Kirigami.Separator {
                Kirigami.FormData.isSection: true
                Kirigami.FormData.label: "Translating"
            }
            Controls.ComboBox {
                Kirigami.FormData.label: "Chapters:"
                Layout.fillWidth: true
                model: [
                    { value: "jit", text: "Translate each chapter as I get to it" },
                    { value: "all", text: "Translate every chapter at once" }
                ]
                textRole: "text"
                valueRole: "value"
                currentIndex: page.config && page.config.translation.mode === "all" ? 1 : 0
                onActivated: page.set("translation.mode", currentValue)
            }
            Controls.Label {
                Layout.fillWidth: true
                Layout.maximumWidth: Kirigami.Units.gridUnit * 24
                wrapMode: Text.Wrap
                opacity: 0.7
                text: "As you get to them: opening the last translated chapter of any novel starts on "
                      + "the next one, without stopping for a name review. Every chapter is downloaded either way."
            }
            Controls.SpinBox {
                Kirigami.FormData.label: "Chapters at once:"
                from: 1
                to: 16
                value: page.config ? page.config.translation.workers : 1
                onValueModified: page.set("translation.workers", value)
            }
            Controls.SpinBox {
                Kirigami.FormData.label: "Characters per request:"
                from: 500
                to: 50000
                stepSize: 500
                editable: true
                value: page.config ? page.config.translation.chunk_size_chars : 4000
                onValueModified: page.set("translation.chunk_size_chars", value)
            }
            Controls.SpinBox {
                Kirigami.FormData.label: "Attempts per request:"
                from: 1
                to: 10
                value: page.config ? page.config.translation.retries : 3
                onValueModified: page.set("translation.retries", value)
            }
            Controls.SpinBox {
                Kirigami.FormData.label: "Earlier requests as context:"
                from: 0
                to: 20
                value: page.config ? page.config.translation.history_length : 5
                onValueModified: page.set("translation.history_length", value)
            }
            Controls.CheckBox {
                Kirigami.FormData.label: "Paragraph matching:"
                text: "Number paragraphs so the original can be shown beside each one"
                checked: page.config ? page.config.translation.paragraph_markers : true
                onToggled: page.set("translation.paragraph_markers", checked)
            }

            Kirigami.Separator {
                Kirigami.FormData.isSection: true
                Kirigami.FormData.label: "Finding names"
            }
            Controls.SpinBox {
                Kirigami.FormData.label: "Chapters at once:"
                from: 1
                to: 16
                value: page.config ? page.config.name_scout.workers : 1
                onValueModified: page.set("name_scout.workers", value)
            }

            Kirigami.Separator {
                Kirigami.FormData.isSection: true
                Kirigami.FormData.label: "Downloading"
            }
            Controls.SpinBox {
                Kirigami.FormData.label: "Seconds between pages:"
                from: 0
                to: 60
                value: page.config ? Math.round(page.config.scraping.delay_between_requests_sec) : 1
                onValueModified: page.set("scraping.delay_between_requests_sec", value)
            }

            Kirigami.Separator {
                id: promptsSection
                Kirigami.FormData.isSection: true
                Kirigami.FormData.label: "Prompts"
            }
            Controls.Label {
                Layout.fillWidth: true
                Layout.maximumWidth: Kirigami.Units.gridUnit * 24
                wrapMode: Text.Wrap
                opacity: 0.7
                text: "What the model is told before each request. Shared with your other devices. "
                      + "For Korean novels, Tsundoku reads \"Japanese\" as \"Korean\" and adds notes on names."
            }
            PromptField {
                Kirigami.FormData.label: "Translating chapters:"
                Kirigami.FormData.labelAlignment: Qt.AlignTop
                key: "content_translation"
            }
            PromptField {
                Kirigami.FormData.label: "Translating titles:"
                Kirigami.FormData.labelAlignment: Qt.AlignTop
                key: "title_translation"
            }
            PromptField {
                Kirigami.FormData.label: "Finding names:"
                Kirigami.FormData.labelAlignment: Qt.AlignTop
                key: "name_scout"
            }

            Kirigami.Separator {
                Kirigami.FormData.isSection: true
                Kirigami.FormData.label: "Dictionary"
            }
            Controls.Label {
                Kirigami.FormData.label: "Japanese:"
                Layout.fillWidth: true
                Layout.maximumWidth: Kirigami.Units.gridUnit * 24
                wrapMode: Text.Wrap
                text: {
                    const dictionary = page.dictionary
                    if (dictionary === null)
                        return ""
                    if (dictionary.activity !== null)
                        return dictionary.activity + "…"
                    if (!dictionary.installed)
                        return "Not installed. With it, pointing at a word in original text shows what it means, without a connection."
                    return dictionary.source + ", " + dictionary.entries.toLocaleString(Qt.locale(), "f", 0)
                           + " entries, " + Math.round(dictionary.bytes / 1e6) + " MB"
                }
            }
            Controls.ProgressBar {
                visible: page.dictionary !== null && page.dictionary.activity !== null
                indeterminate: page.dictionary === null || page.dictionary.progress === null
                value: page.dictionary && page.dictionary.progress !== null ? page.dictionary.progress : 0
            }
            Controls.Label {
                Layout.fillWidth: true
                Layout.maximumWidth: Kirigami.Units.gridUnit * 24
                visible: text !== ""
                wrapMode: Text.Wrap
                color: Kirigami.Theme.negativeTextColor
                text: page.dictionary && page.dictionary.error ? page.dictionary.error : ""
            }
            RowLayout {
                enabled: page.dictionary !== null && page.dictionary.activity === null
                Controls.Button {
                    text: page.dictionary && page.dictionary.installed ? "Update" : "Download (13 MB)"
                    icon.name: "download"
                    onClicked: applicationWindow().unwrap(Backend.installDictionary())
                }
                Controls.Button {
                    visible: page.dictionary !== null && page.dictionary.installed
                    text: "Remove"
                    icon.name: "edit-delete"
                    onClicked: applicationWindow().unwrap(Backend.removeDictionary())
                }
            }
            Controls.Label {
                Layout.fillWidth: true
                Layout.maximumWidth: Kirigami.Units.gridUnit * 24
                wrapMode: Text.Wrap
                textFormat: Text.StyledText
                font: Kirigami.Theme.smallFont
                opacity: 0.7
                text: "Uses <a href=\"https://www.edrdg.org/wiki/JMdict-EDICT_Dictionary_Project.html\">JMdict</a>, the property of the Electronic Dictionary Research and Development Group, under its <a href=\"https://www.edrdg.org/edrdg/licence.html\">licence</a> (CC BY-SA 4.0)."
                onLinkActivated: link => Qt.openUrlExternally(link)
            }

            Kirigami.Separator {
                Kirigami.FormData.isSection: true
                Kirigami.FormData.label: "Files"
            }
            Controls.CheckBox {
                id: textFiles
                Kirigami.FormData.label: "Text files:"
                text: "Also save stories as text files"
                checked: page.config ? page.config.paths.write_text_files : true
                onToggled: page.set("paths.write_text_files", checked)
            }
            Controls.TextField {
                Kirigami.FormData.label: "Text file folder:"
                Layout.fillWidth: true
                enabled: textFiles.checked
                text: page.config ? page.config.paths.output_directory : ""
                onTextEdited: page.set("paths.output_directory", text)
            }
            Controls.Label {
                Kirigami.FormData.label: "Library:"
                Layout.fillWidth: true
                wrapMode: Text.WrapAnywhere
                text: page.info ? page.info.library_path : ""
            }
            Controls.Label {
                Kirigami.FormData.label: "Settings file:"
                Layout.fillWidth: true
                wrapMode: Text.WrapAnywhere
                text: page.info ? page.info.config_path : ""
            }
        }
    }
}
