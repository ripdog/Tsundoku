package nz.tsundoku.app

import android.Manifest
import android.content.pm.PackageManager
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Add
import androidx.compose.material.icons.outlined.ClearAll
import androidx.compose.material.icons.outlined.TaskAlt
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Card
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ExposedDropdownMenu
import androidx.compose.material3.ExposedDropdownMenuBox
import androidx.compose.material3.ExposedDropdownMenuDefaults
import androidx.compose.material3.ExtendedFloatingActionButton
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ExposedDropdownMenuAnchorType
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.Button
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.core.content.ContextCompat
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.jsonObject

/** Asks for permission to show job notifications, once, when the first job is added. */
@Composable
private fun rememberNotificationAsk(): () -> Unit {
    val context = LocalContext.current
    val launcher = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) {}
    return {
        val granted = ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) ==
            PackageManager.PERMISSION_GRANTED
        if (!granted) launcher.launch(Manifest.permission.POST_NOTIFICATIONS)
    }
}

@Composable
fun AddJobDialog(
    backend: Backend,
    initialUrl: String,
    onDismiss: () -> Unit,
    onAdd: (JobRequest) -> Unit,
    title: String = "Add Novel",
    initialRetranslate: Boolean = false,
    /** Limits the job to chapters [initialStart] to [initialEnd]. */
    initialStart: Int? = null,
    initialEnd: Int? = null,
    /** The last chapter the novel's jobs look for names in, if limited. */
    initialScoutLimit: Int? = null,
) {
    var url by remember { mutableStateOf(initialUrl) }
    var start by remember { mutableStateOf(initialStart?.toString().orEmpty()) }
    var end by remember { mutableStateOf(initialEnd?.toString().orEmpty()) }
    var scout by remember { mutableStateOf(true) }
    var scoutLimit by remember { mutableStateOf(initialScoutLimit?.toString().orEmpty()) }
    var review by remember { mutableStateOf(true) }
    var retranslate by remember { mutableStateOf(initialRetranslate) }
    var translateAll by remember { mutableStateOf(false) }
    val askNotifications = rememberNotificationAsk()
    // By default, jobs translate the first chapter, and the rest as they are read.
    val settings = rememberLoader(backend) { raw { settings() }.jsonObject }
    val jitDefault = (settings.value?.get("config").at(TRANSLATION_MODE) as? JsonPrimitive)?.content == "jit"
    // Naming a last chapter, or translating again, means translating all of them.
    val mustTranslateAll = end.isNotEmpty() || retranslate
    val jit = jitDefault && !mustTranslateAll && !translateAll

    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(title) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                OutlinedTextField(
                    value = url,
                    onValueChange = { url = it },
                    label = { Text("Novel address") },
                    placeholder = { Text("https://ncode.syosetu.com/…") },
                    singleLine = true,
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri),
                    modifier = Modifier.fillMaxWidth(),
                )
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    OutlinedTextField(
                        value = start,
                        onValueChange = { start = it.filter(Char::isDigit) },
                        label = { Text("From chapter") },
                        singleLine = true,
                        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
                        modifier = Modifier.weight(1f),
                    )
                    OutlinedTextField(
                        value = end,
                        onValueChange = { end = it.filter(Char::isDigit) },
                        label = { Text("To chapter") },
                        singleLine = true,
                        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
                        modifier = Modifier.weight(1f),
                    )
                }
                Toggle("Find character names", scout) { scout = it }
                if (scout) {
                    OutlinedTextField(
                        value = scoutLimit,
                        onValueChange = { scoutLimit = it.filter(Char::isDigit) },
                        label = { Text("Only look up to chapter") },
                        placeholder = { Text("All chapters") },
                        supportingText = { Text("Remembered for this novel") },
                        singleLine = true,
                        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
                        modifier = Modifier.fillMaxWidth(),
                    )
                }
                if (!jit) {
                    Toggle("Review names before translating", review && scout, enabled = scout) { review = it }
                }
                Toggle("Translate again (keeps earlier translations)", retranslate) { retranslate = it }
                if (jitDefault && !mustTranslateAll) {
                    Toggle("Translate every chapter now", translateAll) { translateAll = it }
                }
                if (jit) {
                    Text(
                        "Downloads every chapter and translates the first. Each further chapter is translated as you read.",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
        },
        confirmButton = {
            TextButton(
                enabled = url.isNotBlank(),
                onClick = {
                    askNotifications()
                    onAdd(
                        JobRequest(
                            url = url.trim(),
                            start = start.toIntOrNull(),
                            end = end.toIntOrNull(),
                            // Until the settings have loaded, let the app decide.
                            mode = settings.value?.let { if (jit) "jit" else "all" },
                            scout = scout,
                            review = review && scout,
                            retranslate = retranslate,
                            // Emptying the field lifts the limit the novel had.
                            scoutLimit = (scoutLimit.toIntOrNull() ?: initialScoutLimit?.let { 0 }).takeIf { scout },
                        ),
                    )
                },
            ) { Text("Add") }
        },
        dismissButton = { TextButton(onClick = onDismiss) { Text("Cancel") } },
    )
}

@Composable
fun Toggle(label: String, checked: Boolean, enabled: Boolean = true, onChange: (Boolean) -> Unit) {
    Row(verticalAlignment = Alignment.CenterVertically) {
        Text(label, Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium)
        Spacer(Modifier.width(8.dp))
        Switch(checked = checked, onCheckedChange = onChange, enabled = enabled)
    }
}

private val stateLabels = mapOf(
    "waiting" to "Waiting",
    "held" to "On hold",
    "running" to "Running",
    "paused" to "Paused",
    "needs_review" to "Needs name review",
    "done" to "Done",
    "failed" to "Failed",
    "cancelled" to "Cancelled",
)

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun JobsScreen(backend: Backend, navigator: Navigator) {
    val jobs = rememberLoader(backend, refreshOn = setOf(Change.Queue)) { call<List<JobEntry>> { jobs() } }
    val (scope, snackbar) = rememberActions()
    var adding by remember { mutableStateOf(false) }

    fun action(name: String, id: Long = 0) {
        scope.act(snackbar) { backend.perform { jobAction(name, id.toULong()) } }
    }

    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text("Jobs") },
                actions = {
                    if (jobs.value.orEmpty().any { it.finished }) {
                        IconButton(onClick = { action("clear_finished") }) {
                            Icon(Icons.Outlined.ClearAll, contentDescription = "Clear finished")
                        }
                    }
                },
            )
        },
        snackbarHost = { SnackbarHost(snackbar) },
        floatingActionButton = {
            ExtendedFloatingActionButton(
                onClick = { adding = true },
                icon = { Icon(Icons.Outlined.Add, contentDescription = null) },
                text = { Text("Add Job") },
            )
        },
    ) { padding ->
        Loaded(jobs, Modifier.padding(padding)) { list ->
            if (list.isEmpty()) {
                Message(
                    title = "No jobs",
                    text = "Jobs download a novel's chapters, find character names and translate them. They run one at a time, and keep going in the background.",
                    modifier = Modifier.padding(padding),
                    icon = Icons.Outlined.TaskAlt,
                )
                return@Loaded
            }
            LazyColumn(
                Modifier.fillMaxSize().padding(padding),
                contentPadding = androidx.compose.foundation.layout.PaddingValues(16.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                items(list, key = { it.id }) { job ->
                    JobCard(
                        job,
                        onAction = { action(it, job.id) },
                        onReview = { navigator.push(Screen.Review(job.id)) },
                    )
                }
            }
        }
    }
    if (adding) {
        AddJobDialog(
            backend = backend,
            initialUrl = "",
            title = "Add Job",
            onDismiss = { adding = false },
            onAdd = { request ->
                adding = false
                scope.act(snackbar) { backend.perform { enqueue(backend.encode(request)) } }
            },
        )
    }
}

@Composable
private fun JobCard(job: JobEntry, onAction: (String) -> Unit, onReview: () -> Unit) {
    Card(Modifier.fillMaxWidth()) {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Text(job.displayTitle, style = MaterialTheme.typography.titleMedium, maxLines = 2, overflow = TextOverflow.Ellipsis)
            val original = job.originalTitle
            if (job.englishTitle != null && original != null) {
                Text(
                    original,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            val range = listOfNotNull(job.spec.start?.let { "from $it" }, job.spec.end?.let { "to $it" })
            Text(
                (listOf(stateLabels[job.state] ?: job.state) + range).joinToString(" · ") +
                    if (job.state == "running" && job.status.activity.isNotEmpty()) " · ${job.status.activity}" else "",
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            if (job.state == "running" && job.status.total > 0) {
                LinearProgressIndicator(
                    progress = { job.status.progress.toFloat() },
                    modifier = Modifier.fillMaxWidth(),
                )
                Text(
                    "${job.status.done} of ${job.status.total} chapters",
                    style = MaterialTheme.typography.labelMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                job.status.workers.values.forEach {
                    Text(
                        "• Chapter ${it.chapter}, ${it.detail}",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
            if (job.problemCounts.isNotEmpty()) {
                Text(
                    job.problemSummary,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.tertiary,
                )
            }
            if (job.chaptersDownloaded > 0 || job.chaptersTranslated > 0) {
                Text(
                    "${job.chaptersDownloaded} ${if (job.chaptersDownloaded == 1) "chapter" else "chapters"} downloaded · ${job.chaptersTranslated} translated",
                    style = MaterialTheme.typography.labelMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            job.error?.let { Text(it, color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodySmall) }
            job.status.notices.takeLast(3).forEach {
                Text(
                    it.message,
                    style = MaterialTheme.typography.bodySmall,
                    color = if (it.error) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 3,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                when (job.state) {
                    "needs_review" -> Button(onClick = onReview) { Text("Review Names") }
                    "running" -> OutlinedButton(onClick = { onAction("pause") }) { Text("Pause") }
                    "paused", "held" -> Button(onClick = { onAction("resume") }) { Text("Resume") }
                    "failed", "cancelled" -> Button(onClick = { onAction("retry") }) { Text("Retry") }
                }
                if (!job.finished) {
                    TextButton(onClick = { onAction("cancel") }) { Text("Cancel") }
                } else {
                    TextButton(onClick = { onAction("remove") }) { Text("Remove") }
                }
            }
        }
    }
}

/** Name kinds, as the library stores them. */
private val parts = listOf("given", "family", "unknown")

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ReviewScreen(backend: Backend, navigator: Navigator, jobId: Long) {
    val rows = remember { mutableStateListOf<ReviewRow>() }
    val loader = rememberLoader(backend, jobId) { call<List<ReviewRow>> { reviewNames(jobId.toULong()) } }
    LaunchedEffect(loader.value) { loader.value?.let { rows.clear(); rows.addAll(it) } }
    val (scope, snackbar) = rememberActions()

    Scaffold(
        topBar = {
            TopAppBar(
                navigationIcon = { BackButton { navigator.back() } },
                title = { Text("Review Names") },
                actions = {
                    TextButton(
                        enabled = loader.value != null,
                        onClick = {
                            scope.act(snackbar, then = { navigator.back() }) {
                                backend.perform { submitReview(jobId.toULong(), backend.encode(rows.toList())) }
                            }
                        },
                    ) { Text("Continue") }
                },
            )
        },
        snackbarHost = { SnackbarHost(snackbar) },
    ) { padding ->
        Loaded(loader, Modifier.padding(padding)) {
            LazyColumn(
                Modifier.fillMaxSize().padding(padding),
                contentPadding = androidx.compose.foundation.layout.PaddingValues(16.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                item {
                    Text(
                        "Check the English names before translation starts. Clear a name to drop it.",
                        style = MaterialTheme.typography.bodyMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                items(rows.size) { index ->
                    val row = rows[index]
                    NameEditor(
                        original = row.original,
                        english = row.english,
                        part = row.part,
                        onEnglish = { rows[index] = row.copy(english = it) },
                        onPart = { rows[index] = row.copy(part = it) },
                    )
                }
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun NameEditor(original: String, english: String, part: String, onEnglish: (String) -> Unit, onPart: (String) -> Unit) {
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Text(original, style = MaterialTheme.typography.titleMedium)
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
            OutlinedTextField(
                value = english,
                onValueChange = onEnglish,
                label = { Text("English") },
                singleLine = true,
                modifier = Modifier.weight(1.4f),
            )
            var open by remember { mutableStateOf(false) }
            ExposedDropdownMenuBox(expanded = open, onExpandedChange = { open = it }, modifier = Modifier.weight(1f)) {
                OutlinedTextField(
                    value = part,
                    onValueChange = {},
                    readOnly = true,
                    label = { Text("Kind") },
                    trailingIcon = { ExposedDropdownMenuDefaults.TrailingIcon(open) },
                    modifier = Modifier.menuAnchor(ExposedDropdownMenuAnchorType.PrimaryNotEditable),
                )
                ExposedDropdownMenu(expanded = open, onDismissRequest = { open = false }) {
                    (parts + part).distinct().forEach {
                        DropdownMenuItem(text = { Text(it) }, onClick = { onPart(it); open = false })
                    }
                }
            }
        }
    }
}
