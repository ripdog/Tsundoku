import QtQuick
import QtQuick.Layouts
import QtQuick.Controls as Controls
import org.kde.kirigami as Kirigami
import nz.tsundoku.app

/// Queues a job for a novel URL.
Kirigami.Dialog {
    id: dialog
    title: "Add Job"
    preferredWidth: Kirigami.Units.gridUnit * 28
    standardButtons: Kirigami.Dialog.Cancel

    /// Jobs translate the first chapter, and the rest as they are read, by default.
    property bool jitDefault: false
    /// Naming the chapters, or translating them again, means translating all of them.
    readonly property bool mustTranslateAll: limitRange.checked || retranslate.checked
    readonly property bool jit: jitDefault && !mustTranslateAll && !translateAll.checked

    /// The last chapter the novel's jobs look for names in, when the dialog opened (0: no limit).
    property int rememberedScoutLimit: 0

    /// `from` and `to` (when not 0) limit the job to those chapters; `lastScouted` (when
    /// not 0) is how far the novel's jobs look for names.
    function open(url, again, from, to, lastScouted) {
        const settings = applicationWindow().unwrap(Backend.settings())
        jitDefault = settings !== null && settings.config.translation.mode === "jit"
        translateAll.checked = false
        urlField.text = url
        limitRange.checked = from > 0
        if (from > 0) {
            start.value = from
            end.value = Math.max(from, to)
        }
        retranslate.checked = again
        scout.checked = true
        rememberedScoutLimit = lastScouted
        limitScout.checked = lastScouted > 0
        scoutLimit.value = lastScouted > 0 ? lastScouted : 10
        review.checked = true
        visible = true
        urlField.forceActiveFocus()
    }

    function submit() {
        const request = {
            url: urlField.text,
            mode: jit ? "jit" : "all",
            scout: scout.checked,
            review: review.checked,
            retranslate: retranslate.checked
        }
        // Without a number the novel keeps the limit it has; 0 lifts it.
        if (scout.checked && limitScout.checked)
            request.scout_limit = scoutLimit.value
        else if (scout.checked && rememberedScoutLimit > 0)
            request.scout_limit = 0
        if (limitRange.checked) {
            request.start = start.value
            request.end = end.value
        }
        if (applicationWindow().unwrap(Backend.enqueue(JSON.stringify(request))) !== null) {
            close()
            applicationWindow().showPassiveNotification("Added to the job queue")
        }
    }

    customFooterActions: [
        Kirigami.Action {
            text: "Add to Queue"
            icon.name: "list-add"
            enabled: urlField.text.trim() !== ""
            onTriggered: dialog.submit()
        }
    ]

    Kirigami.FormLayout {
        Controls.TextField {
            id: urlField
            Kirigami.FormData.label: "Novel URL:"
            Layout.fillWidth: true
            placeholderText: "https://ncode.syosetu.com/n1234ab/"
            onAccepted: if (text.trim() !== "") dialog.submit()
        }
        Controls.Label {
            Layout.fillWidth: true
            wrapMode: Text.Wrap
            opacity: 0.7
            text: "Syosetu, Kakuyomu, Pixiv and Novelpia are supported."
        }

        Controls.CheckBox {
            id: limitRange
            Kirigami.FormData.label: "Chapters:"
            text: "Only some chapters"
        }
        RowLayout {
            visible: limitRange.checked
            Controls.Label { text: "From" }
            Controls.SpinBox { id: start; from: 1; to: 100000; value: 1; editable: true }
            Controls.Label { text: "to" }
            Controls.SpinBox { id: end; from: 1; to: 100000; value: 10; editable: true }
        }

        Controls.CheckBox {
            id: scout
            Kirigami.FormData.label: "Names:"
            text: "Find character names first"
        }
        Controls.CheckBox {
            id: limitScout
            enabled: scout.checked
            text: "Only look in the first chapters"
        }
        RowLayout {
            visible: limitScout.checked && scout.checked
            Controls.Label { text: "Up to chapter" }
            Controls.SpinBox { id: scoutLimit; from: 1; to: 100000; value: 10; editable: true }
        }
        Controls.Label {
            Layout.fillWidth: true
            visible: limitScout.checked && scout.checked
            wrapMode: Text.Wrap
            opacity: 0.7
            text: "Remembered for this novel, so later chapters are translated without looking for names."
        }
        Controls.CheckBox {
            id: review
            visible: !dialog.jit
            enabled: scout.checked
            text: "Let me check the names before translating"
        }
        Controls.CheckBox {
            id: retranslate
            Kirigami.FormData.label: "Translation:"
            text: "Translate chapters again even if already translated"
        }
        Controls.CheckBox {
            id: translateAll
            visible: dialog.jitDefault && !dialog.mustTranslateAll
            text: "Translate every chapter now"
        }
        Controls.Label {
            Layout.fillWidth: true
            visible: dialog.jit
            wrapMode: Text.Wrap
            opacity: 0.7
            text: "Downloads every chapter and translates the first. "
                  + "Each further chapter is translated as you read."
        }
    }
}
