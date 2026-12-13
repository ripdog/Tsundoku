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

    /// `from` and `to` (when not 0) limit the job to those chapters.
    function open(url, again, from, to) {
        urlField.text = url
        limitRange.checked = from > 0
        if (from > 0) {
            start.value = from
            end.value = Math.max(from, to)
        }
        retranslate.checked = again
        scout.checked = true
        limitScout.checked = false
        review.checked = true
        visible = true
        urlField.forceActiveFocus()
    }

    function submit() {
        const request = {
            url: urlField.text,
            scout: scout.checked,
            review: review.checked,
            retranslate: retranslate.checked
        }
        if (scout.checked && limitScout.checked)
            request.scout_limit = scoutLimit.value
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
        Controls.CheckBox {
            id: review
            enabled: scout.checked
            text: "Let me check the names before translating"
        }
        Controls.CheckBox {
            id: retranslate
            Kirigami.FormData.label: "Translation:"
            text: "Translate chapters again even if already translated"
        }
    }
}
