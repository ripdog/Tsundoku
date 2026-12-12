package nz.tsundoku.app

import android.annotation.SuppressLint
import android.webkit.CookieManager
import android.webkit.WebView
import android.webkit.WebViewClient
import androidx.compose.foundation.layout.Arrangement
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
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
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
private enum class Kind { Text, Secret, Whole, Decimal, Flag }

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
private val translationFields = listOf(
    Field("translation.chunk_size_chars", "Chunk size (characters)", Kind.Whole),
    Field("translation.retries", "Retries", Kind.Whole),
    Field("translation.delay_between_requests_sec", "Delay between requests (seconds)", Kind.Decimal),
    Field("translation.history_length", "Earlier chunks given as context", Kind.Whole),
    Field("translation.paragraph_markers", "Paragraph markers (for language flipping)", Kind.Flag),
    Field("name_scout.chunk_size_chars", "Name scout chunk size (characters)", Kind.Whole),
    Field("name_scout.retries", "Name scout retries", Kind.Whole),
    Field("scraping.delay_between_requests_sec", "Delay between page downloads (seconds)", Kind.Decimal),
)
private val deviceFields = listOf(
    Field("translation.workers", "Translation workers", Kind.Whole),
    Field("name_scout.workers", "Name scout workers", Kind.Whole),
)

private fun JsonElement?.at(path: String): JsonElement? =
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
    val (scope, snackbar) = rememberActions()

    fun fill(settings: JsonObject) {
        val config = settings["config"]
        values.clear()
        (apiFields + scoutFields + translationFields + deviceFields).forEach { values[it.path] = shown(config.at(it.path)) }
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
        val fields = apiFields + translationFields + deviceFields + if (separateScout) scoutFields else emptyList()
        for (field in fields) {
            val text = values[field.path].orEmpty().trim()
            val value: JsonElement = when (field.kind) {
                Kind.Text, Kind.Secret -> JsonPrimitive(text)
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

                Heading("Translation", "Shared with your other devices.")
                translationFields.forEach { FieldInput(it, values) { dirty = true } }

                Heading("This device", "Not shared.")
                deviceFields.forEach { FieldInput(it, values) { dirty = true } }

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
