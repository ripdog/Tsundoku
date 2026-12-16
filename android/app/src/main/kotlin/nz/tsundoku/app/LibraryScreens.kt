package nz.tsundoku.app

import android.content.ClipData
import android.content.ClipboardManager
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.MenuBook
import androidx.compose.material.icons.automirrored.outlined.Sort
import androidx.compose.material.icons.outlined.Add
import androidx.compose.material.icons.outlined.BookmarkAdd
import androidx.compose.material.icons.outlined.Check
import androidx.compose.material.icons.outlined.CloudDownload
import androidx.compose.material.icons.outlined.ContentCopy
import androidx.compose.material.icons.outlined.Description
import androidx.compose.material.icons.outlined.EditNote
import androidx.compose.material.icons.outlined.FormatListNumbered
import androidx.compose.material.icons.outlined.MoreVert
import androidx.compose.material.icons.outlined.OpenInBrowser
import androidx.compose.material.icons.outlined.People
import androidx.compose.material.icons.outlined.PlayArrow
import androidx.compose.material.icons.outlined.Refresh
import androidx.compose.material.icons.outlined.Search
import androidx.compose.material.icons.outlined.Translate
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ExtendedFloatingActionButton
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ListItem
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.FlowPreview
import kotlinx.coroutines.flow.filter
import kotlinx.coroutines.flow.onStart
import kotlinx.coroutines.flow.sample

@OptIn(ExperimentalMaterial3Api::class, ExperimentalFoundationApi::class)
@Composable
fun LibraryScreen(backend: Backend, navigator: Navigator) {
    val prefs = LocalContext.current.getSharedPreferences("library", android.content.Context.MODE_PRIVATE)
    var sort by remember { mutableStateOf(LibrarySort.of(prefs.getString("sort", null))) }
    val novels = rememberLoader(backend, sort, refreshOn = setOf(Change.Library)) {
        call<List<NovelView>> { novels(sort.value) }
    }
    var query by remember { mutableStateOf("") }
    var adding by remember { mutableStateOf(false) }
    var sorting by remember { mutableStateOf(false) }
    var menuFor by remember { mutableStateOf<String?>(null) }
    var draft by remember { mutableStateOf<JobDraft?>(null) }
    val (scope, snackbar) = rememberActions()

    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text("Library") },
                actions = {
                    IconButton(onClick = { sorting = true }) {
                        Icon(Icons.AutoMirrored.Outlined.Sort, contentDescription = "Sort")
                    }
                    DropdownMenu(expanded = sorting, onDismissRequest = { sorting = false }) {
                        LibrarySort.entries.forEach { option ->
                            DropdownMenuItem(
                                text = { Text(option.label) },
                                trailingIcon = {
                                    if (option == sort) Icon(Icons.Outlined.Check, contentDescription = "Selected")
                                },
                                onClick = {
                                    sorting = false
                                    sort = option
                                    prefs.edit().putString("sort", option.value).apply()
                                },
                            )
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
                text = { Text("Add Novel") },
            )
        },
    ) { padding ->
        Loaded(novels, Modifier.padding(padding)) { list ->
            if (list.isEmpty()) {
                Message(
                    title = "No novels yet",
                    text = "Add one by its Syosetu, Kakuyomu, Pixiv or Novelpia address, or join sync to bring in your library from another device.",
                    modifier = Modifier.padding(padding),
                    icon = Icons.AutoMirrored.Outlined.MenuBook,
                )
                return@Loaded
            }
            val shown = list.filter {
                query.isBlank() || listOfNotNull(it.title, it.translatedTitle, it.key)
                    .any { text -> text.contains(query.trim(), ignoreCase = true) }
            }
            LazyColumn(Modifier.fillMaxSize().padding(padding)) {
                item {
                    OutlinedTextField(
                        value = query,
                        onValueChange = { query = it },
                        modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 8.dp),
                        placeholder = { Text("Search") },
                        leadingIcon = { Icon(Icons.Outlined.Search, contentDescription = null) },
                        singleLine = true,
                    )
                }
                items(shown, key = { it.key }) { novel ->
                    Box {
                        ListItem(
                            modifier = Modifier.combinedClickable(
                                onClickLabel = "Open",
                                onLongClickLabel = "More actions",
                                onLongClick = { menuFor = novel.key },
                                onClick = { navigator.openStory(novel) },
                            ),
                            headlineContent = { Text(novel.displayTitle, maxLines = 2, overflow = TextOverflow.Ellipsis) },
                            supportingContent = {
                                Text(
                                    listOfNotNull(
                                        novel.title?.takeIf { novel.translatedTitle != null },
                                        "${siteName(novel.site)} · ${novel.translated} of ${novel.chapters} translated",
                                        novel.position?.let { "reading chapter ${it.number}" },
                                        sort.time(novel)?.let { "${sort.verb} ${relativeTime(it)}" },
                                    ).joinToString(" · "),
                                    maxLines = 2,
                                    overflow = TextOverflow.Ellipsis,
                                )
                            },
                        )
                        NovelMenu(novel, menuFor == novel.key, { menuFor = null }, navigator) { draft = it }
                    }
                }
            }
        }
    }
    draft?.let { JobDraftDialog(it, backend, scope, snackbar) { draft = null } }
    if (adding) {
        AddJobDialog(
            backend = backend,
            initialUrl = "",
            onDismiss = { adding = false },
            onAdd = { request ->
                adding = false
                scope.act(snackbar, success = "Added to Jobs") { backend.perform { enqueue(backend.encode(request)) } }
            },
        )
    }
}

@OptIn(ExperimentalMaterial3Api::class, ExperimentalFoundationApi::class)
@Composable
fun NovelScreen(backend: Backend, navigator: Navigator, key: String) {
    val detail = rememberLoader(backend, key, refreshOn = setOf(Change.Library)) {
        call<NovelDetail> { novel(key) }
    }
    val activity = rememberChapterActivity(backend, key, onFinished = detail::reload)
    val (scope, snackbar) = rememberActions()
    var draft by remember { mutableStateOf<JobDraft?>(null) }
    var overflow by remember { mutableStateOf(false) }
    var menuFor by remember { mutableStateOf<Int?>(null) }
    val novel = detail.value?.novel
    val context = LocalContext.current
    val uriHandler = LocalUriHandler.current

    Scaffold(
        topBar = {
            TopAppBar(
                navigationIcon = { BackButton { navigator.back() } },
                title = { Text(novel?.displayTitle ?: "", maxLines = 1, overflow = TextOverflow.Ellipsis) },
                actions = {
                    if (novel != null) {
                        IconButton(onClick = { navigator.push(Screen.Names(key)) }) {
                            Icon(Icons.Outlined.People, contentDescription = "Names")
                        }
                        if (novel.sourceUrl != null) {
                            IconButton(onClick = { draft = JobDraft(novel.sourceUrl, "Get New Chapters", novel.scoutLimit) }) {
                                Icon(Icons.Outlined.CloudDownload, contentDescription = "Get new chapters")
                            }
                            Box {
                                IconButton(onClick = { overflow = true }) {
                                    Icon(Icons.Outlined.MoreVert, contentDescription = "More actions")
                                }
                                DropdownMenu(expanded = overflow, onDismissRequest = { overflow = false }) {
                                    val close = { overflow = false }
                                    MenuEntry("Translate Again…", Icons.Outlined.Refresh, close) {
                                        draft = JobDraft(novel.sourceUrl, "Translate Again", novel.scoutLimit, retranslate = true)
                                    }
                                    MenuEntry("Open on ${siteName(novel.site)}", Icons.Outlined.OpenInBrowser, close) {
                                        uriHandler.openSafely(novel.sourceUrl)
                                    }
                                    MenuEntry("Copy Link", Icons.Outlined.ContentCopy, close) {
                                        context.copyLink(novel.sourceUrl)
                                    }
                                }
                            }
                        }
                    }
                },
            )
        },
        snackbarHost = { SnackbarHost(snackbar) },
        floatingActionButton = {
            val chapters = detail.value?.chapters.orEmpty()
            if (chapters.isNotEmpty()) {
                val number = novel?.position?.number ?: chapters.first().number
                ExtendedFloatingActionButton(
                    onClick = { navigator.push(Screen.Reader(key, number)) },
                    icon = { Icon(Icons.Outlined.PlayArrow, contentDescription = null) },
                    text = { Text(if (novel?.position != null) "Continue" else "Start Reading") },
                )
            }
        },
    ) { padding ->
        Loaded(detail, Modifier.padding(padding)) { (novel, chapters) ->
            LazyColumn(Modifier.fillMaxSize().padding(padding)) {
                item {
                    Column(Modifier.padding(horizontal = 16.dp, vertical = 8.dp)) {
                        novel.title?.let { Text(it, style = MaterialTheme.typography.titleMedium) }
                        Text(
                            "${siteName(novel.site)} · ${novel.translated} of ${novel.chapters} chapters translated" +
                                (novel.position?.let { " · reading chapter ${it.number}" } ?: ""),
                            style = MaterialTheme.typography.bodyMedium,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                    HorizontalDivider()
                }
                items(chapters, key = { it.number }) { chapter ->
                    Box {
                        ListItem(
                            modifier = Modifier.combinedClickable(
                                onClickLabel = "Read",
                                onLongClickLabel = "More actions",
                                onLongClick = { menuFor = chapter.number },
                                onClick = { navigator.push(Screen.Reader(key, chapter.number)) },
                            ),
                            leadingContent = {
                                if (chapter.number in activity) {
                                    CircularProgressIndicator(Modifier.size(24.dp).padding(2.dp), strokeWidth = 2.dp)
                                } else {
                                    Icon(
                                        if (chapter.translations > 0) Icons.Outlined.Description else Icons.Outlined.EditNote,
                                        contentDescription = null,
                                    )
                                }
                            },
                            headlineContent = {
                                Text("${chapter.number}. ${chapter.translatedTitle ?: chapter.title}", maxLines = 2)
                            },
                            supportingContent = {
                                Text(
                                    listOfNotNull(
                                        chapter.title.takeIf { chapter.translatedTitle != null },
                                        activity[chapter.number]?.status ?: when (chapter.translations) {
                                            0 -> "Not translated"
                                            1 -> "Translated"
                                            else -> "${chapter.translations} translations"
                                        },
                                    ).joinToString(" · "),
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                )
                            },
                        )
                        ChapterMenu(
                            novel = novel,
                            chapter = chapter,
                            expanded = menuFor == chapter.number,
                            onDismiss = { menuFor = null },
                            navigator = navigator,
                            onJob = { draft = it },
                            onSetCurrent = {
                                // The start of the chapter, in source paragraphs.
                                scope.act(snackbar, success = "Now reading chapter ${chapter.number}", then = { detail.reload() }) {
                                    backend.perform { savePosition(key, chapter.number.toUInt(), null, true, 0u, 0f) }
                                }
                            },
                        )
                    }
                }
            }
        }
    }
    draft?.let { JobDraftDialog(it, backend, scope, snackbar) { draft = null } }
}

/**
 * What jobs are doing to the chapters of novel [key] right now, by chapter number.
 * Calls [onFinished] when they are done with one.
 */
@OptIn(FlowPreview::class)
@Composable
private fun rememberChapterActivity(backend: Backend, key: String, onFinished: () -> Unit): Map<Int, ChapterActivity> {
    var activity by remember(key) { mutableStateOf(emptyMap<Int, ChapterActivity>()) }
    val finished by rememberUpdatedState(onFinished)
    LaunchedEffect(backend, key) {
        backend.events
            .filter { it == Change.Queue }
            .sample(500)
            .onStart { emit(Change.Queue) }
            .collect {
                val now = runCatching { backend.call<Map<Int, ChapterActivity>> { chaptersInProgress(key) } }
                    .getOrNull() ?: return@collect
                val done = activity.keys.any { it !in now }
                activity = now
                if (done) finished()
            }
    }
    return activity
}

/** Opens a novel from the library: its chapter list, or with only one chapter, that chapter
 * (the chapter list is still in the novel's menu). */
private fun Navigator.openStory(novel: NovelView) {
    val only = novel.resumeChapter
    push(if (novel.chapters == 1 && only != null) Screen.Reader(novel.key, only) else Screen.Novel(novel.key))
}

/** A job to offer in the add-job dialog: for a novel, maybe again, maybe for one chapter. */
private data class JobDraft(
    val url: String,
    val title: String,
    /** The last chapter the novel's jobs look for names in, if limited. */
    val scoutLimit: Int?,
    val retranslate: Boolean = false,
    val chapter: Int? = null,
)

@Composable
private fun JobDraftDialog(
    draft: JobDraft,
    backend: Backend,
    scope: CoroutineScope,
    snackbar: SnackbarHostState,
    onClose: () -> Unit,
) {
    AddJobDialog(
        backend = backend,
        initialUrl = draft.url,
        title = draft.title,
        initialRetranslate = draft.retranslate,
        initialStart = draft.chapter,
        initialEnd = draft.chapter,
        initialScoutLimit = draft.scoutLimit,
        onDismiss = onClose,
        onAdd = { request ->
            onClose()
            scope.act(snackbar, success = "Added to Jobs") { backend.perform { enqueue(backend.encode(request)) } }
        },
    )
}

/** What can be done with a novel: the library's long-press menu. */
@Composable
private fun NovelMenu(
    novel: NovelView,
    expanded: Boolean,
    onDismiss: () -> Unit,
    navigator: Navigator,
    onJob: (JobDraft) -> Unit,
) {
    val context = LocalContext.current
    val uriHandler = LocalUriHandler.current
    val url = novel.sourceUrl
    DropdownMenu(expanded = expanded, onDismissRequest = onDismiss) {
        val resume = novel.resumeChapter
        MenuEntry(
            if (novel.position != null && resume != null) "Continue Reading (Chapter $resume)" else "Start Reading",
            Icons.Outlined.PlayArrow,
            onDismiss,
            enabled = resume != null,
        ) { resume?.let { navigator.push(Screen.Reader(novel.key, it)) } }
        MenuEntry("Chapters", Icons.Outlined.FormatListNumbered, onDismiss) { navigator.push(Screen.Novel(novel.key)) }
        HorizontalDivider()
        MenuEntry("Get New Chapters", Icons.Outlined.CloudDownload, onDismiss, enabled = url != null) {
            url?.let { onJob(JobDraft(it, "Get New Chapters", novel.scoutLimit)) }
        }
        MenuEntry("Translate Again…", Icons.Outlined.Refresh, onDismiss, enabled = url != null) {
            url?.let { onJob(JobDraft(it, "Translate Again", novel.scoutLimit, retranslate = true)) }
        }
        MenuEntry("Names", Icons.Outlined.People, onDismiss) { navigator.push(Screen.Names(novel.key)) }
        HorizontalDivider()
        MenuEntry("Open on ${siteName(novel.site)}", Icons.Outlined.OpenInBrowser, onDismiss, enabled = url != null) {
            url?.let(uriHandler::openSafely)
        }
        MenuEntry("Copy Link", Icons.Outlined.ContentCopy, onDismiss, enabled = url != null) {
            url?.let(context::copyLink)
        }
    }
}

/** A chapter's long-press menu. */
@Composable
private fun ChapterMenu(
    novel: NovelView,
    chapter: ChapterItem,
    expanded: Boolean,
    onDismiss: () -> Unit,
    navigator: Navigator,
    onJob: (JobDraft) -> Unit,
    onSetCurrent: () -> Unit,
) {
    val context = LocalContext.current
    val uriHandler = LocalUriHandler.current
    val translated = chapter.translations > 0
    DropdownMenu(expanded = expanded, onDismissRequest = onDismiss) {
        MenuEntry("Read", Icons.AutoMirrored.Outlined.MenuBook, onDismiss) {
            navigator.push(Screen.Reader(novel.key, chapter.number))
        }
        MenuEntry("Read Original", Icons.Outlined.Translate, onDismiss) {
            navigator.push(Screen.Reader(novel.key, chapter.number, original = true))
        }
        MenuEntry(
            "Set as Current Chapter",
            Icons.Outlined.BookmarkAdd,
            onDismiss,
            enabled = novel.position?.number != chapter.number,
            action = onSetCurrent,
        )
        HorizontalDivider()
        MenuEntry(
            if (translated) "Translate Again…" else "Translate…",
            Icons.Outlined.Refresh,
            onDismiss,
            enabled = novel.sourceUrl != null,
        ) {
            novel.sourceUrl?.let {
                onJob(
                    JobDraft(
                        it,
                        "Translate Chapter ${chapter.number}",
                        novel.scoutLimit,
                        retranslate = translated,
                        chapter = chapter.number,
                    ),
                )
            }
        }
        HorizontalDivider()
        MenuEntry("Open on ${siteName(novel.site)}", Icons.Outlined.OpenInBrowser, onDismiss, enabled = chapter.sourceUrl != null) {
            chapter.sourceUrl?.let(uriHandler::openSafely)
        }
        MenuEntry("Copy Link", Icons.Outlined.ContentCopy, onDismiss, enabled = chapter.sourceUrl != null) {
            chapter.sourceUrl?.let(context::copyLink)
        }
    }
}

@Composable
private fun MenuEntry(
    text: String,
    icon: ImageVector,
    onDismiss: () -> Unit,
    enabled: Boolean = true,
    action: () -> Unit,
) {
    DropdownMenuItem(
        text = { Text(text) },
        leadingIcon = { Icon(icon, contentDescription = null) },
        enabled = enabled,
        onClick = {
            onDismiss()
            action()
        },
    )
}

/** Opens a link in the browser; does nothing if there is none to open it. */
private fun androidx.compose.ui.platform.UriHandler.openSafely(url: String) {
    runCatching { openUri(url) }
}

/** Copies a link. Android shows its own confirmation. */
private fun android.content.Context.copyLink(url: String) {
    getSystemService(ClipboardManager::class.java)?.setPrimaryClip(ClipData.newPlainText("Link", url))
}
