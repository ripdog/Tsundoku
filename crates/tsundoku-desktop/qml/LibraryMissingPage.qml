import QtQuick
import QtQuick.Layouts
import QtQuick.Dialogs
import QtQuick.Controls as Controls
import org.kde.kirigami as Kirigami
import nz.tsundoku.app

/// Shown when the library isn't in the stories folder: that folder's drive may not be
/// connected. Nothing is created until the user says so.
Kirigami.Page {
    id: page
    title: "Library"

    /// Where the library should be (`MissingLibrary`).
    readonly property var missing: Backend.libraryMissing === "" ? null : JSON.parse(Backend.libraryMissing)
    readonly property bool folderFound: missing !== null && missing.folder_found
    readonly property string earlier: missing !== null && missing.earlier ? missing.earlier : ""

    function open(how, folder) {
        applicationWindow().unwrap(Backend.openLibrary(how, folder || ""))
        if (Backend.libraryMissing !== "" && how === "search")
            applicationWindow().showPassiveNotification("Still no library there")
    }

    ColumnLayout {
        anchors.centerIn: parent
        width: Math.min(parent.width - Kirigami.Units.gridUnit * 4, Kirigami.Units.gridUnit * 34)
        spacing: Kirigami.Units.largeSpacing

        Kirigami.PlaceholderMessage {
            Layout.fillWidth: true
            icon.name: page.folderFound ? "folder-open" : "drive-removable-media"
            text: page.folderFound ? "No library in the stories folder" : "The stories folder was not found"
            explanation: {
                if (page.missing === null)
                    return ""
                if (!page.folderFound)
                    return page.missing.folder + " isn't there. If it is on a drive that isn't "
                         + "connected, connect it and search again."
                let text = "Tsundoku keeps its library beside the stories, in " + page.missing.folder + "."
                if (page.earlier !== "")
                    text += " The library this computer used before is in " + page.earlier + "."
                return text
            }
        }

        Flow {
            Layout.alignment: Qt.AlignHCenter
            Layout.maximumWidth: parent.width
            spacing: Kirigami.Units.smallSpacing

            Controls.Button {
                text: "Search Again"
                icon.name: "view-refresh"
                onClicked: page.open("search")
            }
            Controls.Button {
                text: "Change Location…"
                icon.name: "folder-open"
                onClicked: folderDialog.open()
            }
            Controls.Button {
                visible: page.folderFound && page.earlier !== ""
                text: "Move Library Here"
                icon.name: "edit-move"
                onClicked: page.open("move")
            }
            Controls.Button {
                text: "New Library"
                icon.name: "list-add"
                onClicked: newDialog.open()
            }
        }
    }

    FolderDialog {
        id: folderDialog
        title: "Choose the Stories Folder"
        onAccepted: page.open("folder", selectedFolder.toString())
    }

    Kirigami.PromptDialog {
        id: newDialog
        title: "New Library"
        subtitle: page.missing === null ? ""
            : (page.folderFound ? "" : page.missing.folder + " will be created. ")
              + "The new library starts empty"
              + (page.earlier !== "" ? "; the one in " + page.earlier + " is left as it is." : ".")
        standardButtons: Kirigami.Dialog.Cancel
        customFooterActions: [
            Kirigami.Action {
                text: "Create"
                icon.name: "list-add"
                onTriggered: {
                    newDialog.close()
                    page.open("new")
                }
            }
        ]
    }
}
