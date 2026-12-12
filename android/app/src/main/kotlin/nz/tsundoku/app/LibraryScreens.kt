package nz.tsundoku.app

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.MenuBook
import androidx.compose.material.icons.automirrored.outlined.Sort
import androidx.compose.material.icons.outlined.Check
import androidx.compose.material.icons.outlined.Add
import androidx.compose.material.icons.outlined.CloudDownload
import androidx.compose.material.icons.outlined.Description
import androidx.compose.material.icons.outlined.EditNote
import androidx.compose.material.icons.outlined.People
import androidx.compose.material.icons.outlined.PlayArrow
import androidx.compose.material.icons.outlined.Search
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
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp

@OptIn(ExperimentalMaterial3Api::class)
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
                    ListItem(
                        modifier = Modifier.clickable { navigator.push(Screen.Novel(novel.key)) },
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
                }
            }
        }
    }
    if (adding) {
        AddJobDialog(
            initialUrl = "",
            onDismiss = { adding = false },
            onAdd = { request ->
                adding = false
                scope.act(snackbar, success = "Added to Jobs") { backend.perform { enqueue(backend.encode(request)) } }
            },
        )
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun NovelScreen(backend: Backend, navigator: Navigator, key: String) {
    val detail = rememberLoader(backend, key, refreshOn = setOf(Change.Library)) {
        call<NovelDetail> { novel(key) }
    }
    val (scope, snackbar) = rememberActions()
    var updating by remember { mutableStateOf(false) }
    val novel = detail.value?.novel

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
                            IconButton(onClick = { updating = true }) {
                                Icon(Icons.Outlined.CloudDownload, contentDescription = "Get new chapters")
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
                    ListItem(
                        modifier = Modifier.clickable { navigator.push(Screen.Reader(key, chapter.number)) },
                        leadingContent = {
                            Icon(
                                if (chapter.translations > 0) Icons.Outlined.Description else Icons.Outlined.EditNote,
                                contentDescription = null,
                            )
                        },
                        headlineContent = {
                            Text("${chapter.number}. ${chapter.translatedTitle ?: chapter.title}", maxLines = 2)
                        },
                        supportingContent = {
                            Text(
                                listOfNotNull(
                                    chapter.title.takeIf { chapter.translatedTitle != null },
                                    when (chapter.translations) {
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
                }
            }
        }
    }
    if (updating && novel?.sourceUrl != null) {
        AddJobDialog(
            initialUrl = novel.sourceUrl,
            title = "Get New Chapters",
            onDismiss = { updating = false },
            onAdd = { request ->
                updating = false
                scope.act(snackbar, success = "Added to Jobs") { backend.perform { enqueue(backend.encode(request)) } }
            },
        )
    }
}
