package nz.tsundoku.app

import android.annotation.SuppressLint
import android.webkit.CookieManager
import android.webkit.WebView
import android.webkit.WebViewClient
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.Login
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.ListItem
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import kotlinx.coroutines.launch
import androidx.compose.foundation.clickable
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.jsonObject

/** A config field the settings page edits. */
private enum class Kind { Text, Secret, Whole, Decimal, Flag, Mode, Prompt }

private data class Field(val path: String, val label: String, val kind: Kind)

private val apiFields = listOf(
    Field("api.base_url", "API address", Kind.Text),
    Field("api.model", "Model", Kind.Text),
    Field("api.key", "API key", Kind.Secret),
)
private val scoutFields = listOf(
    Field("scout_api.base_url", "Name scout API address", Kind.Text),
    Field("scout_api.model", "Name scout model", Kind.Text),
    Field("scout_api.key", "Name scout API key", Kind.Secret),
)
/** Which chapters jobs translate: `jit` or `all`. */
const val TRANSLATION_MODE = "translation.mode"

private val translationFields = listOf(
    Field(TRANSLATION_MODE, "Translate each chapter as I get to it", Kind.Mode),
    Field("translation.chunk_size_chars", "Chunk size (characters)", Kind.Whole),
    Field("translation.retries", "Retries", Kind.Whole),
    Field("translation.delay_between_requests_sec", "Delay between requests (seconds)", Kind.Decimal),
    Field("translation.history_length", "Earlier chunks given as context", Kind.Whole),
    Field("translation.paragraph_markers", "Paragraph markers (for language flipping)", Kind.Flag),
    Field("name_scout.chunk_size_chars", "Name scout chunk size (characters)", Kind.Whole),
    Field("name_scout.retries", "Name scout retries", Kind.Whole),
    Field("scraping.delay_between_requests_sec", "Delay between page downloads (seconds)", Kind.Decimal),
)
private val promptFields = listOf(
    Field("prompts.content_translation", "Translating chapters", Kind.Prompt),
    Field("prompts.title_translation", "Translating titles", Kind.Prompt),
    Field("prompts.name_scout", "Finding names", Kind.Prompt),
)
private val deviceFields = listOf(
    Field("translation.workers", "Translation workers", Kind.Whole),
    Field("name_scout.workers", "Name scout workers", Kind.Whole),
)

internal fun JsonElement?.at(path: String): JsonElement? =
    path.split('.').fold(this) { node, part -> (node as? JsonObject)?.get(part) }

private fun JsonObject.with(path: List<String>, value: JsonElement): JsonObject {
    val head = path.first()
    val next = if (path.size == 1) value else ((this[head] as? JsonObject) ?: JsonObject(emptyMap())).with(path.drop(1), value)
    return JsonObject(this + (head to next))
}

private fun shown(element: JsonElement?): String = when (element) {
    null, JsonNull -> ""
    is JsonPrimitive -> element.content
    else -> element.toString()
}

/** Settings shared with other devices, plus this device's own. Logins for Pixiv and Novelpia. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SettingsScreen(backend: Backend, navigator: Navigator) {
    val loader = rememberLoader(backend) { raw { settings() }.jsonObject }
    val values = remember { mutableStateMapOf<String, String>() }
    var separateScout by remember { mutableStateOf(false) }
    var dirty by remember { mutableStateOf(false) }
    var lockDialog by remember { mutableStateOf<LockDialog?>(null) }
    val (scope, snackbar) = rememberActions()

    fun fill(settings: JsonObject) {
        val config = settings["config"]
        values.clear()
        (apiFields + scoutFields + translationFields + promptFields + deviceFields).forEach { values[it.path] = shown(config.at(it.path)) }
        separateScout = config.at("scout_api").let { it != null && it != JsonNull }
        dirty = false
    }
    LaunchedEffect(loader.value) { loader.value?.let(::fill) }
    // Another device changed shared settings: show them, unless mid-edit.
    LaunchedEffect(Unit) {
        backend.events.collect { if (it == Change.Settings && !dirty) loader.reload() }
    }

    fun complain(message: String) {
        scope.launch { snackbar.showSnackbar(message) }
    }

    fun save() {
        val settings = loader.value ?: return
        var config = settings["config"]?.jsonObject ?: return
        val fields = apiFields + translationFields + promptFields + deviceFields + if (separateScout) scoutFields else emptyList()
        for (field in fields) {
            val text = values[field.path].orEmpty().trim()
            val value: JsonElement = when (field.kind) {
                Kind.Text, Kind.Secret, Kind.Mode -> JsonPrimitive(text)
                Kind.Prompt -> JsonPrimitive(text.ifEmpty { return complain("${field.label}: the prompt is empty") })
                Kind.Whole -> JsonPrimitive(text.toLongOrNull() ?: return complain("${field.label}: enter a whole number"))
                Kind.Decimal -> JsonPrimitive(text.toDoubleOrNull() ?: return complain("${field.label}: enter a number"))
                Kind.Flag -> JsonPrimitive(text.toBooleanStrictOrNull() ?: false)
            }
            config = config.with(field.path.split('.'), value)
        }
        if (!separateScout) config = JsonObject(config + ("scout_api" to JsonNull))
        scope.launch {
            try {
                // Notes are problems worth knowing about (a missing key, say); the save stands.
                val notes = backend.call<List<String>> { saveSettings(config.toString()) }
                dirty = false
                loader.reload()
                snackbar.showSnackbar(notes.joinToString("\n").ifEmpty { "Saved" })
            } catch (error: BackendException) {
                snackbar.showSnackbar(error.message ?: "Could not save")
            }
        }
    }

    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text("Settings") },
                actions = { TextButton(enabled = dirty, onClick = ::save) { Text("Save") } },
            )
        },
        snackbarHost = { SnackbarHost(snackbar) },
    ) { padding ->
        Loaded(loader, Modifier.padding(padding)) {
            Column(
                Modifier.fillMaxSize().padding(padding).verticalScroll(rememberScrollState()).padding(16.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Heading("Translation API", "Shared with your other devices.")
                apiFields.forEach { FieldInput(it, values) { dirty = true } }
                Toggle("Separate API for finding names", separateScout) { separateScout = it; dirty = true }
                if (separateScout) scoutFields.forEach { FieldInput(it, values) { dirty = true } }

                Heading(
                    "Translation",
                    "Shared with your other devices. When chapters are translated as you get to them, opening " +
                        "the last translated chapter starts on the next one, without a name review.",
                )
                translationFields.forEach { FieldInput(it, values) { dirty = true } }

                Heading(
                    "Prompts",
                    "What the model is told before each request. Shared with your other devices. " +
                        "For Korean novels, Tsundoku reads \"Japanese\" as \"Korean\" and adds notes on names.",
                )
                val defaults = loader.value?.get("default_prompts")
                promptFields.forEach { field ->
                    PromptInput(field, values, shown(defaults.at(field.path.substringAfter('.')))) { dirty = true }
                }

                Heading("This device", "Not shared.")
                deviceFields.forEach { FieldInput(it, values) { dirty = true } }

                AppLockSettings(onDialog = { lockDialog = it })

                Heading("Site logins", "Some Pixiv and Novelpia novels need you to be logged in. The login is shared with your other devices.")
                LoginSite.entries.forEach { site ->
                    ListItem(
                        modifier = Modifier.clickable { navigator.push(Screen.Login(site)) },
                        leadingContent = { Icon(Icons.AutoMirrored.Outlined.Login, contentDescription = null) },
                        headlineContent = { Text("Log in to ${site.label}") },
                    )
                }
                HorizontalDivider()
                Text(
                    "Tsundoku ${backend.core.version()}",
                    style = MaterialTheme.typography.labelMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
    }
    lockDialog?.let { kind ->
        LockPasswordDialog(kind) { done ->
            lockDialog = null
            done?.let { scope.launch { snackbar.showSnackbar(it) } }
        }
    }
}

@Composable
private fun Heading(title: String, note: String) {
    Column(Modifier.padding(top = 8.dp)) {
        Text(title, style = MaterialTheme.typography.titleMedium, color = MaterialTheme.colorScheme.primary)
        Text(note, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}

@Composable
private fun FieldInput(field: Field, values: MutableMap<String, String>, onChange: () -> Unit) {
    val value = values[field.path].orEmpty()
    if (field.kind == Kind.Flag) {
        Toggle(field.label, value == "true") { values[field.path] = it.toString(); onChange() }
        return
    }
    if (field.kind == Kind.Mode) {
        Toggle(field.label, value == "jit") { values[field.path] = if (it) "jit" else "all"; onChange() }
        return
    }
    OutlinedTextField(
        value = value,
        onValueChange = { values[field.path] = it; onChange() },
        label = { Text(field.label) },
        singleLine = true,
        visualTransformation = if (field.kind == Kind.Secret) PasswordVisualTransformation() else
            androidx.compose.ui.text.input.VisualTransformation.None,
        keyboardOptions = KeyboardOptions(
            keyboardType = when (field.kind) {
                Kind.Whole -> KeyboardType.Number
                Kind.Decimal -> KeyboardType.Decimal
                Kind.Secret -> KeyboardType.Password
                else -> KeyboardType.Uri
            },
        ),
        modifier = Modifier.fillMaxWidth().widthIn(max = 640.dp),
    )
}

/** A prompt, several lines long, with a way back to the built-in one ([builtIn]). */
@Composable
private fun PromptInput(field: Field, values: MutableMap<String, String>, builtIn: String, onChange: () -> Unit) {
    val value = values[field.path].orEmpty()
    Column(Modifier.fillMaxWidth().widthIn(max = 640.dp)) {
        OutlinedTextField(
            value = value,
            onValueChange = { values[field.path] = it; onChange() },
            label = { Text(field.label) },
            minLines = 3,
            maxLines = 12,
            textStyle = MaterialTheme.typography.bodySmall,
            modifier = Modifier.fillMaxWidth(),
        )
        TextButton(
            enabled = builtIn.isNotEmpty() && value != builtIn,
            onClick = { values[field.path] = builtIn; onChange() },
        ) { Text("Reset to default") }
    }
}

/** What a password dialog for the app lock is for. */
private enum class LockDialog { Set, Change, TurnOff }

/** The app lock's settings: this device's own, and saved as soon as they change. */
@Composable
private fun AppLockSettings(onDialog: (LockDialog) -> Unit) {
    val context = LocalContext.current
    val biometricsAvailable = remember { AppLock.biometricsAvailable(context) }
    var timeoutMenu by remember { mutableStateOf(false) }
    Heading("App lock", "This device only. Asks for a password to open Tsundoku, or to come back to it.")
    Toggle("Lock with a password", AppLock.enabled) { on ->
        onDialog(if (on) LockDialog.Set else LockDialog.TurnOff)
    }
    if (!AppLock.enabled) return
    Toggle("Unlock with fingerprint or face", AppLock.biometrics, enabled = biometricsAvailable) {
        AppLock.allowBiometrics(it)
    }
    if (!biometricsAvailable) {
        Text(
            "No fingerprint or face is set up on this device.",
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
    Box {
        ListItem(
            modifier = Modifier.clickable { timeoutMenu = true },
            headlineContent = { Text("Lock when away") },
            supportingContent = {
                Text(AppLock.timeouts.firstOrNull { it.first == AppLock.timeoutMs }?.second ?: "After ${AppLock.timeoutMs / 1000} seconds")
            },
        )
        DropdownMenu(expanded = timeoutMenu, onDismissRequest = { timeoutMenu = false }) {
            AppLock.timeouts.forEach { (ms, label) ->
                DropdownMenuItem(text = { Text(label) }, onClick = { AppLock.setTimeout(ms); timeoutMenu = false })
            }
        }
    }
    ListItem(
        modifier = Modifier.clickable { onDialog(LockDialog.Change) },
        headlineContent = { Text("Change the password") },
    )
}

/** Sets, changes or turns off the app lock's password. [onClose] gets what to tell, if it was done. */
@Composable
private fun LockPasswordDialog(kind: LockDialog, onClose: (done: String?) -> Unit) {
    var current by remember { mutableStateOf("") }
    var new by remember { mutableStateOf("") }
    var repeat by remember { mutableStateOf("") }
    var error by remember { mutableStateOf<String?>(null) }
    var working by remember { mutableStateOf(false) }
    val scope = rememberCoroutineScope()
    val needsCurrent = kind != LockDialog.Set
    val needsNew = kind != LockDialog.TurnOff

    fun confirm() {
        if (working) return
        error = when {
            needsCurrent && current.isEmpty() -> "Enter the current password"
            needsNew && new.isEmpty() -> "Enter a password"
            needsNew && new != repeat -> "The passwords don't match"
            else -> null
        }
        if (error != null) return
        working = true
        scope.launch {
            val done = when (kind) {
                LockDialog.Set -> {
                    AppLock.setPassword(new)
                    true
                }
                LockDialog.Change -> AppLock.matches(current).also { if (it) AppLock.setPassword(new) }
                LockDialog.TurnOff -> AppLock.disable(current)
            }
            working = false
            if (!done) {
                error = "Wrong password"
                return@launch
            }
            onClose(
                when (kind) {
                    LockDialog.Set -> "Tsundoku will ask for this password"
                    LockDialog.Change -> "Password changed"
                    LockDialog.TurnOff -> "App lock turned off"
                },
            )
        }
    }

    AlertDialog(
        onDismissRequest = { if (!working) onClose(null) },
        title = {
            Text(
                when (kind) {
                    LockDialog.Set -> "Set a password"
                    LockDialog.Change -> "Change the password"
                    LockDialog.TurnOff -> "Turn off the app lock"
                },
            )
        },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                if (kind == LockDialog.Set) {
                    Text(
                        "If you forget it, the only way back in is to clear Tsundoku's storage in " +
                            "Android's settings, which removes everything it keeps on this device.",
                        style = MaterialTheme.typography.bodySmall,
                    )
                }
                if (needsCurrent) {
                    PasswordField(
                        current,
                        { current = it; error = null },
                        "Current password",
                        imeAction = if (needsNew) ImeAction.Next else ImeAction.Done,
                        onDone = ::confirm,
                    )
                }
                if (needsNew) {
                    PasswordField(
                        new,
                        { new = it; error = null },
                        if (needsCurrent) "New password" else "Password",
                        imeAction = ImeAction.Next,
                    )
                    PasswordField(repeat, { repeat = it; error = null }, "Repeat it", onDone = ::confirm)
                }
                error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
            }
        },
        confirmButton = {
            TextButton(enabled = !working, onClick = ::confirm) {
                Text(if (kind == LockDialog.TurnOff) "Turn off" else "Save")
            }
        },
        dismissButton = {
            TextButton(enabled = !working, onClick = { onClose(null) }) { Text("Cancel") }
        },
    )
}

/** Sites whose login cookies the scrapers use. */
enum class LoginSite(val label: String, val site: String, val domain: String, val loginUrl: String, val cookieUrl: String) {
    Pixiv("Pixiv", "pixiv", "pixiv.net", "https://accounts.pixiv.net/login", "https://www.pixiv.net"),
    Novelpia("Novelpia", "novelpia", "novelpia.com", "https://novelpia.com/page/login", "https://novelpia.com"),
}

/** Logs in to a site in a WebView, then keeps its cookies for the scrapers. */
@SuppressLint("SetJavaScriptEnabled")
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun LoginScreen(backend: Backend, navigator: Navigator, site: LoginSite) {
    val (scope, snackbar) = rememberActions()
    Scaffold(
        topBar = {
            TopAppBar(
                navigationIcon = { BackButton { navigator.back() } },
                title = { Text("Log in to ${site.label}") },
                actions = {
                    TextButton(onClick = {
                        val cookies = CookieManager.getInstance().getCookie(site.cookieUrl).orEmpty()
                        scope.act(snackbar, then = { navigator.back() }) {
                            if (cookies.isBlank()) throw BackendException("Not logged in yet")
                            backend.perform { saveLoginCookies(site.site, site.domain, cookies) }
                        }
                    }) { Text("Done") }
                },
            )
        },
        snackbarHost = { SnackbarHost(snackbar) },
    ) { padding ->
        AndroidView(
            modifier = Modifier.fillMaxSize().padding(padding),
            factory = { context ->
                WebView(context).apply {
                    settings.javaScriptEnabled = true
                    settings.domStorageEnabled = true
                    webViewClient = WebViewClient()
                    CookieManager.getInstance().setAcceptCookie(true)
                    loadUrl(site.loginUrl)
                }
            },
        )
    }
}
