package nz.tsundoku.app

import android.app.Activity
import android.content.ClipData
import android.content.ClipDescription
import android.content.ClipboardManager
import android.content.Context
import android.content.ContextWrapper
import android.os.PersistableBundle
import android.view.WindowManager
import androidx.compose.foundation.Image
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Computer
import androidx.compose.material.icons.outlined.PhoneAndroid
import androidx.compose.material.icons.outlined.QrCodeScanner
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ListItem
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.FilterQuality
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.DialogProperties
import androidx.compose.ui.window.SecureFlagPolicy
import androidx.activity.compose.rememberLauncherForActivityResult
import com.google.zxing.BarcodeFormat
import com.journeyapps.barcodescanner.BarcodeEncoder
import com.journeyapps.barcodescanner.ScanContract
import com.journeyapps.barcodescanner.ScanOptions
import java.text.DateFormat
import java.util.Date
import kotlinx.coroutines.launch

private val stateText = mapOf(
    "connecting" to "Connecting…",
    "syncing" to "Syncing…",
    "idle" to "Up to date",
    "offline" to "Offline",
    "off" to "Not running",
)

/** Copies a secret, marked so the keyboard and clipboard previews don't show it. */
private fun copySecret(context: Context, text: String) {
    val clip = ClipData.newPlainText("Tsundoku pairing code", text).apply {
        description.extras = PersistableBundle().apply { putBoolean(ClipDescription.EXTRA_IS_SENSITIVE, true) }
    }
    context.getSystemService(ClipboardManager::class.java).setPrimaryClip(clip)
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SyncScreen(backend: Backend) {
    val status = rememberLoader(backend, refreshOn = setOf(Change.Sync)) { call<SyncStatus> { syncStatus() } }
    val configured = status.value?.configured == true
    val devices = rememberLoader(backend, configured, refreshOn = setOf(Change.Sync)) {
        if (configured) call<List<DeviceView>> { syncDevices() } else emptyList()
    }
    val (scope, snackbar) = rememberActions()
    var pairing by remember { mutableStateOf<PairingCode?>(null) }
    var recovery by remember { mutableStateOf(false) }
    var leaving by remember { mutableStateOf(false) }
    var removing by remember { mutableStateOf<DeviceView?>(null) }

    Scaffold(
        topBar = { TopAppBar(title = { Text("Sync") }) },
        snackbarHost = { SnackbarHost(snackbar) },
    ) { padding ->
        Loaded(status, Modifier.padding(padding)) { current ->
            Column(
                Modifier.fillMaxSize().padding(padding).verticalScroll(rememberScrollState()).padding(16.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                if (!current.configured) {
                    JoinForm(backend, current.error) { status.reload() }
                    return@Column
                }
                Card(
                    colors = CardDefaults.cardColors(
                        containerColor = if (current.state == "offline") MaterialTheme.colorScheme.errorContainer
                        else MaterialTheme.colorScheme.secondaryContainer,
                    ),
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Column(Modifier.padding(16.dp)) {
                        Text(stateText[current.state] ?: current.state, style = MaterialTheme.typography.titleMedium)
                        Text("Last synced ${relativeTime(current.lastSyncMs)}", style = MaterialTheme.typography.bodyMedium)
                        current.error?.let { Text(it, style = MaterialTheme.typography.bodySmall) }
                    }
                }
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Button(onClick = { backend.core.syncNow() }) { Text("Sync Now") }
                    OutlinedButton(onClick = {
                        scope.act(snackbar) { pairing = backend.call<PairingCode> { syncPairingCode() } }
                    }) { Text("Add Device") }
                }
                Detail("This device", "${current.deviceName} (${current.device})")
                Detail("Relay", current.relay.orEmpty())
                Detail("Relay fingerprint", current.relayFingerprint.orEmpty(), mono = true)
                Detail(
                    "Keys",
                    if (current.keys == "wrapped") "Sealed by this phone's key store" else current.keys.orEmpty(),
                )

                Text("Devices", style = MaterialTheme.typography.titleMedium, modifier = Modifier.padding(top = 8.dp))
                devices.value.orEmpty().forEach { device ->
                    ListItem(
                        leadingContent = {
                            Icon(
                                if (device.thisDevice) Icons.Outlined.PhoneAndroid else Icons.Outlined.Computer,
                                contentDescription = null,
                            )
                        },
                        headlineContent = { Text(device.name + if (device.thisDevice) " (this device)" else "") },
                        supportingContent = { Text("${device.short} · last seen ${relativeTime(device.lastSeenMs)}") },
                        trailingContent = {
                            if (!device.thisDevice) TextButton(onClick = { removing = device }) { Text("Remove") }
                        },
                    )
                }

                Row(horizontalArrangement = Arrangement.spacedBy(8.dp), modifier = Modifier.padding(top = 8.dp)) {
                    OutlinedButton(onClick = { recovery = true }) { Text("Recovery Passphrase") }
                    TextButton(onClick = { leaving = true }) { Text("Leave Vault") }
                }
            }
        }
    }

    pairing?.let { code -> PairingDialog(code) { pairing = null } }
    if (recovery) {
        RecoveryDialog(
            generate = { backend.call<String> { syncGeneratePassphrase() } },
            onDismiss = { recovery = false },
            onSet = { passphrase ->
                scope.act(snackbar, success = "Recovery passphrase set", then = { recovery = false }) {
                    backend.perform { syncSetRecovery(passphrase) }
                }
            },
        )
    }
    removing?.let { device ->
        AlertDialog(
            onDismissRequest = { removing = null },
            title = { Text("Remove Device") },
            text = { Text("Remove “${device.name}” from the vault? It keeps what it already has, but can no longer sync.") },
            confirmButton = {
                TextButton(onClick = {
                    removing = null
                    scope.act(snackbar, then = { devices.reload() }) { backend.perform { syncRemoveDevice(device.fingerprint) } }
                }) { Text("Remove") }
            },
            dismissButton = { TextButton(onClick = { removing = null }) { Text("Cancel") } },
        )
    }
    if (leaving) {
        AlertDialog(
            onDismissRequest = { leaving = false },
            title = { Text("Leave Vault") },
            text = { Text("Stop syncing on this device and forget its sync keys? The library here stays. To join again you will need a new pairing code.") },
            confirmButton = {
                TextButton(onClick = {
                    leaving = false
                    scope.act(snackbar, then = { status.reload() }) { backend.perform { syncLeave() } }
                }) { Text("Leave") }
            },
            dismissButton = { TextButton(onClick = { leaving = false }) { Text("Cancel") } },
        )
    }
}

@Composable
private fun Detail(label: String, value: String, mono: Boolean = false) {
    Column {
        Text(label, style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
        Text(
            value,
            style = MaterialTheme.typography.bodyMedium.let { if (mono) it.copy(fontFamily = FontFamily.Monospace) else it },
        )
    }
}

/** Joins with a setup or pairing code, typed, pasted or scanned; then recovers if needed. */
@Composable
private fun JoinForm(backend: Backend, error: String?, onJoined: () -> Unit) {
    var code by remember { mutableStateOf("") }
    var name by remember { mutableStateOf(backend.core.defaultDeviceName()) }
    var passphrase by remember { mutableStateOf("") }
    var needsRecovery by remember { mutableStateOf(false) }
    var busy by remember { mutableStateOf(false) }
    var problem by remember { mutableStateOf(error) }
    val scope = androidx.compose.runtime.rememberCoroutineScope()
    val scanner = rememberLauncherForActivityResult(ScanContract()) { result ->
        result.contents?.let { code = it }
    }

    fun finish(result: JoinResult) {
        needsRecovery = !result.done
        if (result.done) onJoined()
    }

    fun attempt(work: suspend () -> JoinResult) {
        busy = true
        problem = null
        scope.launch {
            try {
                finish(work())
            } catch (failure: BackendException) {
                problem = failure.message
            } finally {
                busy = false
            }
        }
    }

    Column(Modifier.widthIn(max = 640.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Text(
            "Sync keeps your library, reading places, names and settings the same on all your devices. " +
                "It is end-to-end encrypted: your relay stores only data it cannot read.",
            style = MaterialTheme.typography.bodyMedium,
        )
        problem?.let { Text(it, color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodyMedium) }
        if (!needsRecovery) {
            OutlinedTextField(
                value = code,
                onValueChange = { code = it },
                label = { Text("Setup or pairing code") },
                singleLine = true,
                visualTransformation = PasswordVisualTransformation(),
                trailingIcon = {
                    IconButton(onClick = {
                        scanner.launch(
                            ScanOptions()
                                .setDesiredBarcodeFormats(ScanOptions.QR_CODE)
                                .setPrompt("Scan the code shown under Add Device on your other device")
                                .setBeepEnabled(false)
                                .setOrientationLocked(false),
                        )
                    }) { Icon(Icons.Outlined.QrCodeScanner, contentDescription = "Scan a QR code") }
                },
                modifier = Modifier.fillMaxWidth(),
            )
            OutlinedTextField(
                value = name,
                onValueChange = { name = it },
                label = { Text("This device's name") },
                singleLine = true,
                modifier = Modifier.fillMaxWidth(),
            )
            Button(enabled = !busy && code.isNotBlank(), onClick = {
                attempt { backend.call<JoinResult> { syncJoin(code.trim(), name) } }
            }) { Text(if (busy) "Joining…" else "Join") }
            Text(
                "For your first device, use a setup code from your relay (tsundoku-relay invite). " +
                    "For more devices, use Add Device on a device already in sync, and scan its QR code here.",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        } else {
            Text(
                "This relay already holds a vault. Enter its recovery passphrase to restore it on this device.",
                style = MaterialTheme.typography.bodyMedium,
            )
            OutlinedTextField(
                value = passphrase,
                onValueChange = { passphrase = it },
                label = { Text("Recovery passphrase") },
                singleLine = true,
                visualTransformation = PasswordVisualTransformation(),
                modifier = Modifier.fillMaxWidth(),
            )
            Button(enabled = !busy && passphrase.isNotEmpty(), onClick = {
                attempt { backend.call<JoinResult> { syncRecover(passphrase) } }
            }) { Text(if (busy) "Restoring…" else "Restore") }
        }
    }
}

/** Dialogs showing secrets stay out of screenshots, screen recordings and casting. */
private val secretDialog = DialogProperties(securePolicy = SecureFlagPolicy.SecureOn)

/**
 * Marks the activity's window secure while this is in the composition, so the screen
 * behind a secret (and the recent-apps thumbnail) can't be captured either.
 */
@Composable
private fun SecureWindow() {
    val activity = LocalContext.current.findActivity()
    DisposableEffect(activity) {
        val window = activity?.window
        window?.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
        onDispose { window?.clearFlags(WindowManager.LayoutParams.FLAG_SECURE) }
    }
}

private tailrec fun Context.findActivity(): Activity? = when (this) {
    is Activity -> this
    is ContextWrapper -> baseContext.findActivity()
    else -> null
}

@Composable
private fun PairingDialog(code: PairingCode, onDismiss: () -> Unit) {
    val context = LocalContext.current
    val image = remember(code) {
        BarcodeEncoder().encodeBitmap(code.code, BarcodeFormat.QR_CODE, 720, 720).asImageBitmap()
    }
    SecureWindow()
    AlertDialog(
        properties = secretDialog,
        onDismissRequest = onDismiss,
        title = { Text("Add a Device") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Text(
                    "This code contains your vault key. Show it only to your own device, and don't send it through chat or email.",
                    color = MaterialTheme.colorScheme.error,
                    style = MaterialTheme.typography.bodyMedium,
                )
                Image(
                    image,
                    contentDescription = "Pairing QR code",
                    filterQuality = FilterQuality.None,
                    modifier = Modifier.size(240.dp),
                )
                Text(
                    "Scan it from Sync on the new device, or copy the code. It works once, until " +
                        DateFormat.getTimeInstance(DateFormat.SHORT).format(Date(code.expiresMs)) + ".",
                    style = MaterialTheme.typography.bodySmall,
                )
            }
        },
        confirmButton = { TextButton(onClick = onDismiss) { Text("Close") } },
        dismissButton = { TextButton(onClick = { copySecret(context, code.code) }) { Text("Copy Code") } },
    )
}

@Composable
private fun RecoveryDialog(generate: suspend () -> String, onDismiss: () -> Unit, onSet: (String) -> Unit) {
    var first by remember { mutableStateOf("") }
    var second by remember { mutableStateOf("") }
    var generated by remember { mutableStateOf("") }
    val scope = rememberCoroutineScope()
    SecureWindow()
    AlertDialog(
        properties = secretDialog,
        onDismissRequest = onDismiss,
        title = { Text("Recovery Passphrase") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(
                    "If every device is lost, a new setup code from your relay and this passphrase bring the vault back. " +
                        "Anyone holding the relay's data can try to guess it, so use several uncommon words, " +
                        "or generate one and write it down.",
                    style = MaterialTheme.typography.bodyMedium,
                )
                OutlinedTextField(
                    value = first,
                    onValueChange = { first = it; generated = "" },
                    label = { Text("Passphrase") },
                    singleLine = true,
                    visualTransformation = PasswordVisualTransformation(),
                )
                OutlinedTextField(
                    value = second,
                    onValueChange = { second = it; generated = "" },
                    label = { Text("Again") },
                    singleLine = true,
                    visualTransformation = PasswordVisualTransformation(),
                    isError = second.isNotEmpty() && second != first,
                )
                TextButton(onClick = {
                    scope.launch {
                        runCatching { generate() }.onSuccess {
                            first = it
                            second = it
                            generated = it
                        }
                    }
                }) { Text("Generate One") }
                if (generated.isNotEmpty()) {
                    Text("Write this down:", style = MaterialTheme.typography.labelMedium)
                    SelectionContainer {
                        Text(generated, fontFamily = FontFamily.Monospace)
                    }
                }
            }
        },
        confirmButton = {
            TextButton(enabled = first.length >= 12 && first == second, onClick = { onSet(first) }) { Text("Set Passphrase") }
        },
        dismissButton = { TextButton(onClick = onDismiss) { Text("Cancel") } },
    )
}
