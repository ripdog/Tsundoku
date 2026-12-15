import QtQuick
import QtQuick.Layouts
import QtQuick.Controls as Controls
import org.kde.kirigami as Kirigami
import nz.tsundoku.app

/// The job queue: one job runs at a time; the rest wait their turn.
Kirigami.ScrollablePage {
    id: page
    title: "Jobs"

    property var jobs: []
    /// Entry ids in order. Changes only when entries come or go, so progress
    /// updates refresh the cards in place instead of rebuilding them.
    property var ids: []

    readonly property var stateNames: ({
        waiting: "Waiting",
        held: "On hold",
        running: "Running",
        paused: "Paused",
        needs_review: "Needs name review",
        done: "Done",
        failed: "Failed",
        cancelled: "Cancelled"
    })

    function reload() {
        const value = applicationWindow().unwrap(Backend.jobs())
        if (value === null)
            return
        jobs = value
        const newIds = value.map(job => job.id)
        if (JSON.stringify(newIds) !== JSON.stringify(ids))
            ids = newIds
    }

    function englishTitle(job) {
        return job.translated_title || job.status.novel_translated_title || ""
    }

    /// "Network errors: 3 · Content refusals: 1"
    function problems(job) {
        return job.problem_counts
            .map(problem => problem.label.charAt(0).toUpperCase() + problem.label.slice(1) + ": " + problem.count)
            .join(" · ")
    }

    function act(action, id) {
        applicationWindow().unwrap(Backend.jobAction(action, id))
    }

    function summary(job) {
        if (job.state === "done")
            return job.chapters_translated
                   + (job.chapters_translated === 1 ? " chapter" : " chapters")
                   + " translated, " + job.chapters_downloaded + " in the library"
        if (job.state === "failed")
            return job.error || "Failed"
        return job.status.activity || ""
    }

    actions: [
        Kirigami.Action {
            text: "Add Job"
            icon.name: "list-add"
            onTriggered: applicationWindow().addJob()
        },
        Kirigami.Action {
            text: "Clear Finished"
            icon.name: "edit-clear-history"
            enabled: page.jobs.some(job => ["done", "failed", "cancelled"].includes(job.state))
            onTriggered: page.act("clear_finished", 0)
        }
    ]

    Component.onCompleted: reload()

    Connections {
        target: Backend
        function onQueueChanged() { page.reload() }
    }

    ListView {
        id: list
        model: page.ids
        spacing: Kirigami.Units.largeSpacing
        topMargin: Kirigami.Units.largeSpacing
        bottomMargin: Kirigami.Units.largeSpacing

        delegate: Kirigami.AbstractCard {
            id: card
            required property int index
            readonly property var job: page.jobs[index]
            readonly property bool active: ["running", "paused", "needs_review"].includes(job.state)
            readonly property bool finished: ["done", "failed", "cancelled"].includes(job.state)

            x: Kirigami.Units.largeSpacing
            width: ListView.view.width - Kirigami.Units.largeSpacing * 2

            contentItem: ColumnLayout {
                spacing: Kirigami.Units.smallSpacing

                RowLayout {
                    id: titleRow
                    Layout.fillWidth: true
                    readonly property string english: page.englishTitle(card.job)
                    // The original title follows the English one when both fit.
                    readonly property bool showOriginal: english !== "" && !!card.job.title
                        && heading.implicitWidth + original.implicitWidth + stateChip.implicitWidth
                           + spacing * 2 <= width

                    Kirigami.Heading {
                        id: heading
                        Layout.fillWidth: !titleRow.showOriginal
                        level: 4
                        elide: Text.ElideRight
                        text: titleRow.english || card.job.title || card.job.spec.url
                    }
                    Controls.Label {
                        id: original
                        Layout.fillWidth: true
                        visible: titleRow.showOriginal
                        elide: Text.ElideRight
                        opacity: 0.7
                        text: card.job.title || ""
                    }
                    Kirigami.Chip {
                        id: stateChip
                        text: page.stateNames[card.job.state] || card.job.state
                        checkable: false
                        closable: false
                        icon.name: card.job.state === "failed" ? "dialog-error"
                                   : card.job.state === "done" ? "dialog-ok"
                                   : card.job.state === "needs_review" ? "im-user" : ""
                    }
                }

                Controls.Label {
                    Layout.fillWidth: true
                    visible: !!card.job.title
                    elide: Text.ElideMiddle
                    opacity: 0.7
                    text: card.job.spec.url
                          + (card.job.spec.start || card.job.spec.end
                             ? " · chapters " + (card.job.spec.start || 1) + "–" + (card.job.spec.end || "end") : "")
                          + (card.job.spec.retranslate ? " · translating again" : "")
                }

                Controls.ProgressBar {
                    Layout.fillWidth: true
                    visible: card.active && card.job.status.total > 0
                    from: 0
                    to: 1
                    value: card.job.status.progress
                }

                Controls.Label {
                    Layout.fillWidth: true
                    visible: text !== ""
                    wrapMode: Text.Wrap
                    text: page.summary(card.job)
                          + (card.active && card.job.status.total > 0
                             ? " (" + card.job.status.done + " of " + card.job.status.total + ")" : "")
                    color: card.job.state === "failed" ? Kirigami.Theme.negativeTextColor : Kirigami.Theme.textColor
                }

                Repeater {
                    model: card.active ? Object.values(card.job.status.workers) : []
                    delegate: Controls.Label {
                        required property var modelData
                        Layout.fillWidth: true
                        text: "• Chapter " + modelData.chapter + ", " + modelData.detail
                        opacity: 0.8
                        elide: Text.ElideRight
                    }
                }

                Controls.Label {
                    Layout.fillWidth: true
                    visible: card.job.problem_counts.length > 0
                    wrapMode: Text.Wrap
                    color: Kirigami.Theme.neutralTextColor
                    text: page.problems(card.job)
                }

                Kirigami.InlineMessage {
                    Layout.fillWidth: true
                    visible: card.job.state === "needs_review"
                    type: Kirigami.MessageType.Information
                    text: card.job.status.review_error
                          ? "The names could not be read: " + card.job.status.review_error
                          : "Check the character names before translation starts."
                    actions: [
                        Kirigami.Action {
                            text: "Review Names"
                            icon.name: "document-edit"
                            onTriggered: applicationWindow().reviewNames(card.job.id)
                        }
                    ]
                }

                Controls.Label {
                    Layout.fillWidth: true
                    visible: card.job.status.notices.length > 0 && !card.finished
                    wrapMode: Text.Wrap
                    opacity: 0.8
                    color: card.job.status.notices.length > 0
                           && card.job.status.notices[card.job.status.notices.length - 1].error
                           ? Kirigami.Theme.negativeTextColor : Kirigami.Theme.neutralTextColor
                    text: card.job.status.notices.length > 0
                          ? card.job.status.notices[card.job.status.notices.length - 1].message
                            + (card.job.status.notices.length > 1
                               ? " (" + card.job.status.notices.length + " notices)" : "")
                          : ""
                }

                Kirigami.ActionToolBar {
                    Layout.fillWidth: true
                    alignment: Qt.AlignRight
                    actions: [
                        Kirigami.Action {
                            text: card.job.state === "waiting" ? "Hold" : "Pause"
                            icon.name: "media-playback-pause"
                            visible: ["waiting", "running", "needs_review"].includes(card.job.state)
                            onTriggered: page.act("pause", card.job.id)
                        },
                        Kirigami.Action {
                            text: "Resume"
                            icon.name: "media-playback-start"
                            visible: ["held", "paused"].includes(card.job.state)
                            onTriggered: page.act("resume", card.job.id)
                        },
                        Kirigami.Action {
                            text: "Cancel"
                            icon.name: "dialog-cancel"
                            visible: !card.finished
                            onTriggered: page.act("cancel", card.job.id)
                        },
                        Kirigami.Action {
                            text: "Run Again"
                            icon.name: "view-refresh"
                            visible: card.finished
                            onTriggered: page.act("retry", card.job.id)
                        },
                        Kirigami.Action {
                            text: "Remove"
                            icon.name: "list-remove"
                            visible: !card.active
                            onTriggered: page.act("remove", card.job.id)
                        }
                    ]
                }
            }
        }

        Kirigami.PlaceholderMessage {
            anchors.centerIn: parent
            width: parent.width - Kirigami.Units.gridUnit * 4
            visible: list.count === 0
            icon.name: "view-task"
            text: "No jobs"
            explanation: "Jobs download a novel's chapters, find character names and translate them. They run one at a time."
            helpfulAction: Kirigami.Action {
                text: "Add Job"
                icon.name: "list-add"
                onTriggered: applicationWindow().addJob()
            }
        }
    }
}
