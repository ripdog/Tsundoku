import QtQuick
import QtQuick.Layouts
import QtQuick.Controls as Controls
import org.kde.kirigami as Kirigami
import org.kde.kirigami.delegates as Delegates
import nz.tsundoku.app

/// Sets up sync and shows how it is going.
Kirigami.ScrollablePage {
    id: page
    title: "Sync"

    property var status: null
    property var devices: []
    property bool busy: false
    property bool needsRecovery: false
    readonly property bool configured: status !== null && status.configured

    readonly property var stateText: ({
        connecting: "Connecting…",
        syncing: "Syncing…",
        idle: "Up to date",
        offline: "Offline",
        off: "Not running"
    })

    function reload() {
        const value = applicationWindow().unwrap(Backend.syncStatus())
        if (value !== null)
            status = value
    }

    function when(ms) {
        if (!ms)
            return ""
        const date = new Date(ms)
        const today = new Date().toDateString() === date.toDateString()
        return today ? date.toLocaleTimeString(Qt.locale(), Locale.ShortFormat)
                     : date.toLocaleString(Qt.locale(), Locale.ShortFormat)
    }

    // Pairing codes hold the vault key: mark them so clipboard history skips them.
    function copySecret(text) {
        Backend.copySecret(text)
        applicationWindow().showPassiveNotification("Copied")
    }

    Component.onCompleted: {
        reload()
        if (configured)
            Backend.syncDevices()
    }

    Timer {
        // Keeps "last synced" current.
        interval: 30000
        running: true
        repeat: true
        onTriggered: page.reload()
    }


    Connections {
        target: Backend
        function onSyncChanged() { page.reload() }
        function onSyncTaskFinished(task, result) {
            const response = JSON.parse(result)
            if (task === "join") {
                page.busy = false
                if (!response.ok) {
                    applicationWindow().showPassiveNotification(response.error, "long")
                    return
                }
                page.needsRecovery = !response.value.done
                if (response.value.done) {
                    codeField.text = ""
                    passphraseField.text = ""
                    applicationWindow().showPassiveNotification(
                        response.value.kind === "new_vault" ? "Created a new vault" : "Joined the vault")
                    page.reload()
                    Backend.syncDevices()
                    if (response.value.kind === "new_vault")
                        recoveryDialog.open()
                }
            } else if (task === "devices") {
                if (response.ok)
                    page.devices = response.value
            } else if (task === "pairing") {
                page.busy = false
                if (response.ok)
                    pairingDialog.show(response.value)
                else
                    applicationWindow().showPassiveNotification(response.error, "long")
            } else if (task === "remove") {
                if (response.ok)
                    Backend.syncDevices()
                else
                    applicationWindow().showPassiveNotification(response.error, "long")
            } else if (task === "recovery") {
                page.busy = false
                if (response.ok) {
                    recoveryDialog.close()
                    applicationWindow().showPassiveNotification("Recovery passphrase set")
                } else {
                    applicationWindow().showPassiveNotification(response.error, "long")
                }
            }
        }
    }

    actions: [
        Kirigami.Action {
            text: "Sync Now"
            icon.name: "view-refresh"
            visible: page.configured
            onTriggered: Backend.syncNow()
        },
        Kirigami.Action {
            text: "Add Device"
            icon.name: "list-add"
            visible: page.configured
            enabled: !page.busy
            onTriggered: {
                page.busy = true
                Backend.syncPairingCode()
            }
        },
        Kirigami.Action {
            text: "Recovery Passphrase…"
            icon.name: "lock"
            visible: page.configured
            displayHint: Kirigami.DisplayHint.AlwaysHide
            onTriggered: recoveryDialog.open()
        },
        Kirigami.Action {
            text: "Leave Vault…"
            icon.name: "edit-delete-remove"
            visible: page.configured
            displayHint: Kirigami.DisplayHint.AlwaysHide
            onTriggered: leaveDialog.open()
        }
    ]

    ColumnLayout {
        spacing: Kirigami.Units.largeSpacing

        // ----- Not set up -----

        Controls.Label {
            Layout.fillWidth: true
            visible: !page.configured
            wrapMode: Text.Wrap
            text: "Sync keeps your library, reading places, names and settings the same on all your devices. "
                  + "It is end-to-end encrypted: your relay stores only data it cannot read."
        }

        Kirigami.InlineMessage {
            Layout.fillWidth: true
            visible: page.status !== null && !page.configured && !!page.status.error
            type: Kirigami.MessageType.Error
            text: page.status && page.status.error ? page.status.error : ""
        }

        Kirigami.FormLayout {
            Layout.fillWidth: true
            visible: !page.configured && !page.needsRecovery

            Kirigami.PasswordField {
                id: codeField
                Kirigami.FormData.label: "Code:"
                Layout.fillWidth: true
                Layout.maximumWidth: Kirigami.Units.gridUnit * 30
                placeholderText: "tsundoku1-…"
            }
            Controls.TextField {
                id: nameField
                Kirigami.FormData.label: "This device's name:"
                Layout.fillWidth: true
                Layout.maximumWidth: Kirigami.Units.gridUnit * 30
                text: Backend.defaultDeviceName()
            }
            Controls.Button {
                text: page.busy ? "Joining…" : "Join"
                icon.name: "network-connect"
                enabled: !page.busy && codeField.text.trim() !== ""
                onClicked: {
                    page.busy = true
                    Backend.syncJoin(codeField.text, nameField.text)
                }
            }
            Controls.Label {
                Layout.fillWidth: true
                Layout.maximumWidth: Kirigami.Units.gridUnit * 30
                wrapMode: Text.Wrap
                opacity: 0.7
                text: "For your first device, use a setup code from your relay (tsundoku-relay invite). "
                      + "For more devices, use Add Device on a device already in sync."
            }
        }

        Kirigami.FormLayout {
            Layout.fillWidth: true
            visible: !page.configured && page.needsRecovery

            Kirigami.InlineMessage {
                Kirigami.FormData.isSection: true
                Layout.fillWidth: true
                Layout.maximumWidth: Kirigami.Units.gridUnit * 40
                visible: true
                type: Kirigami.MessageType.Information
                text: "This relay already holds a vault. Enter its recovery passphrase to restore it on this device."
            }
            Kirigami.PasswordField {
                id: passphraseField
                Kirigami.FormData.label: "Recovery passphrase:"
                Layout.fillWidth: true
                Layout.maximumWidth: Kirigami.Units.gridUnit * 30
                onAccepted: restoreButton.clicked()
            }
            Controls.Button {
                id: restoreButton
                text: page.busy ? "Restoring…" : "Restore"
                icon.name: "document-revert"
                enabled: !page.busy && passphraseField.text !== ""
                onClicked: {
                    page.busy = true
                    Backend.syncRecover(passphraseField.text)
                }
            }
        }

        // ----- Set up -----

        Kirigami.InlineMessage {
            Layout.fillWidth: true
            visible: page.configured
            showCloseButton: false
            type: page.status && page.status.state === "offline" ? Kirigami.MessageType.Warning
                  : Kirigami.MessageType.Positive
            icon.name: page.status && page.status.state === "offline" ? "network-disconnect" : "folder-sync"
            text: page.status === null ? ""
                  : (page.stateText[page.status.state] || page.status.state)
                    + (page.status.last_sync_ms ? " · last synced " + page.when(page.status.last_sync_ms) : "")
                    + (page.status.error ? "\n" + page.status.error : "")
        }

        Kirigami.FormLayout {
            Layout.fillWidth: true
            visible: page.configured

            Controls.Label {
                Kirigami.FormData.label: "This device:"
                text: page.status && page.status.device_name
                      ? page.status.device_name + " (" + page.status.device + ")" : ""
            }
            Controls.Label {
                Kirigami.FormData.label: "Relay:"
                text: page.status && page.status.relay ? page.status.relay : ""
            }
            Controls.Label {
                Kirigami.FormData.label: "Relay fingerprint:"
                Layout.fillWidth: true
                wrapMode: Text.WrapAnywhere
                font.family: "monospace"
                text: page.status && page.status.relay_fingerprint ? page.status.relay_fingerprint : ""
            }
            Controls.Label {
                Kirigami.FormData.label: "Keys:"
                Layout.fillWidth: true
                wrapMode: Text.Wrap
                text: !page.status ? ""
                      : page.status.keys === "keyring" ? "In the system keyring"
                      : page.status.keys === "wrapped" ? "Sealed by the system key store"
                      : "In the config folder, readable only by you (no system keyring was found)"
            }
        }

        Kirigami.Heading {
            visible: page.configured
            level: 3
            text: "Devices"
        }

        Repeater {
            model: page.configured ? page.devices : []
            delegate: Delegates.SubtitleDelegate {
                required property var modelData
                Layout.fillWidth: true
                icon.name: modelData.this_device ? "computer" : "smartphone"
                text: modelData.name + (modelData.this_device ? " (this device)" : "")
                subtitle: modelData.short + " · last seen " + page.when(modelData.last_seen_ms)
                down: false
                hoverEnabled: false

                Controls.ToolButton {
                    anchors.right: parent.right
                    anchors.rightMargin: Kirigami.Units.largeSpacing
                    anchors.verticalCenter: parent.verticalCenter
                    visible: !modelData.this_device
                    icon.name: "list-remove"
                    text: "Remove"
                    onClicked: {
                        removeDialog.device = modelData
                        removeDialog.open()
                    }
                }
            }
        }
    }

    Kirigami.PromptDialog {
        id: pairingDialog
        property var pairing: null
        title: "Add a Device"
        preferredWidth: Kirigami.Units.gridUnit * 30
        standardButtons: Kirigami.Dialog.Close

        function show(value) {
            pairing = value
            open()
        }

        ColumnLayout {
            spacing: Kirigami.Units.largeSpacing
            Kirigami.InlineMessage {
                Layout.fillWidth: true
                visible: true
                type: Kirigami.MessageType.Warning
                text: "This code contains your vault key. Enter it only on your own device, and don't send it through chat or email."
            }
            Image {
                // The Android app scans it: Sync, then the scan button beside the code field.
                Layout.alignment: Qt.AlignHCenter
                Layout.preferredWidth: Kirigami.Units.gridUnit * 14
                Layout.preferredHeight: Layout.preferredWidth
                fillMode: Image.PreserveAspectFit
                smooth: false
                sourceSize.width: Layout.preferredWidth
                sourceSize.height: Layout.preferredHeight
                source: pairingDialog.pairing
                        ? "data:image/svg+xml;base64," + Qt.btoa(pairingDialog.pairing.qr_svg)
                        : ""
            }
            Controls.TextArea {
                Layout.fillWidth: true
                readOnly: true
                wrapMode: TextEdit.WrapAnywhere
                font.family: "monospace"
                text: pairingDialog.pairing ? pairingDialog.pairing.code : ""
            }
            RowLayout {
                Controls.Label {
                    Layout.fillWidth: true
                    wrapMode: Text.Wrap
                    opacity: 0.7
                    text: pairingDialog.pairing
                          ? "Scan the QR code with the Android app, or paste the code under Sync on the new device (or run tsundoku sync join). It works once, until "
                            + page.when(pairingDialog.pairing.expires_ms) + "."
                          : ""
                }
                Controls.Button {
                    text: "Copy"
                    icon.name: "edit-copy"
                    onClicked: page.copySecret(pairingDialog.pairing.code)
                }
            }
        }
    }

    Kirigami.Dialog {
        id: recoveryDialog
        title: "Recovery Passphrase"
        preferredWidth: Kirigami.Units.gridUnit * 26
        standardButtons: Kirigami.Dialog.Cancel
        onOpened: {
            firstPassphrase.text = ""
            secondPassphrase.text = ""
            generatedPassphrase.text = ""
        }

        customFooterActions: [
            Kirigami.Action {
                text: page.busy ? "Saving…" : "Set Passphrase"
                icon.name: "lock"
                enabled: !page.busy && firstPassphrase.text.length >= 12
                         && firstPassphrase.text === secondPassphrase.text
                onTriggered: {
                    page.busy = true
                    Backend.syncSetRecovery(firstPassphrase.text)
                }
            }
        ]

        Kirigami.FormLayout {
            Controls.Label {
                Layout.fillWidth: true
                Layout.preferredWidth: Kirigami.Units.gridUnit * 20
                wrapMode: Text.Wrap
                text: "If every device is lost, a new setup code from your relay and this passphrase bring the vault back. Anyone holding the relay's data can try to guess it, so use several uncommon words, or generate one and write it down."
            }
            Kirigami.PasswordField {
                id: firstPassphrase
                Kirigami.FormData.label: "Passphrase:"
                Layout.fillWidth: true
                onTextEdited: generatedPassphrase.text = ""
            }
            Kirigami.PasswordField {
                id: secondPassphrase
                Kirigami.FormData.label: "Again:"
                Layout.fillWidth: true
                onTextEdited: generatedPassphrase.text = ""
            }
            Controls.Button {
                text: "Generate One"
                icon.name: "roll"
                onClicked: {
                    const response = JSON.parse(Backend.syncGeneratePassphrase())
                    if (!response.ok) {
                        applicationWindow().showPassiveNotification(response.error)
                        return
                    }
                    firstPassphrase.text = response.value
                    secondPassphrase.text = response.value
                    generatedPassphrase.text = response.value
                }
            }
            Controls.TextField {
                id: generatedPassphrase
                Kirigami.FormData.label: "Write this down:"
                Layout.fillWidth: true
                visible: text.length > 0
                // Read-only but selectable, so it can go into a password manager.
                readOnly: true
                font.family: "monospace"
            }
        }
    }

    Kirigami.PromptDialog {
        id: removeDialog
        property var device: null
        title: "Remove Device"
        subtitle: device ? "Remove “" + device.name + "” from the vault? It keeps what it already has, but can no longer sync." : ""
        standardButtons: Kirigami.Dialog.Cancel
        customFooterActions: [
            Kirigami.Action {
                text: "Remove"
                icon.name: "list-remove"
                onTriggered: {
                    Backend.syncRemoveDevice(removeDialog.device.fingerprint)
                    removeDialog.close()
                }
            }
        ]
    }

    Kirigami.PromptDialog {
        id: leaveDialog
        title: "Leave Vault"
        subtitle: "Stop syncing on this device and forget its sync keys? The library here stays. To join again you will need a new pairing code."
        standardButtons: Kirigami.Dialog.Cancel
        customFooterActions: [
            Kirigami.Action {
                text: "Leave"
                icon.name: "edit-delete-remove"
                onTriggered: {
                    applicationWindow().unwrap(Backend.syncLeave())
                    leaveDialog.close()
                    page.devices = []
                    page.reload()
                }
            }
        ]
    }
}
