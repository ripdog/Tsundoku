package nz.tsundoku.app

import android.content.Context
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.displayCutout
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.union
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.NavigateBefore
import androidx.compose.material.icons.automirrored.outlined.NavigateNext
import androidx.compose.material.icons.outlined.MoreVert
import androidx.compose.material.icons.outlined.Translate
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.material3.TopAppBarState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.input.nestedscroll.nestedScroll
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.em
import androidx.compose.ui.unit.sp
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import java.text.DateFormat
import java.util.Date
import kotlinx.coroutines.FlowPreview
import kotlinx.coroutines.flow.debounce
import kotlinx.coroutines.flow.distinctUntilChanged

/** Reader preferences: per device, like the desktop's. */
private class ReaderPrefs(context: Context) {
    private val prefs = context.getSharedPreferences("reader", Context.MODE_PRIVATE)
    var fontSize by mutableFloatStateOf(prefs.getFloat("font_size", 18f))
        private set
    var serif by mutableStateOf(prefs.getBoolean("serif", true))
        private set

    fun fontSize(size: Float) {
        fontSize = size.coerceIn(12f, 32f)
        prefs.edit().putFloat("font_size", fontSize).apply()
    }

    fun serif(on: Boolean) {
        serif = on
        prefs.edit().putBoolean("serif", on).apply()
    }
}

/** The row at the top of the list (after the heading), and how far through it. */
private fun LazyListState.topRow(): Pair<Int, Float> {
    val first = layoutInfo.visibleItemsInfo.firstOrNull { it.index >= 1 } ?: return 0 to 0f
    val scrolled = (layoutInfo.viewportStartOffset - first.offset).coerceAtLeast(0)
    val fraction = if (first.size > 0) (scrolled.toFloat() / first.size).coerceIn(0f, 1f) else 0f
    return (first.index - 1) to fraction
}

/** Scrolls so `row` (and `fraction` of it) is at the top. */
private suspend fun LazyListState.scrollToRow(row: Int, fraction: Float) {
    val index = row + 1
    scrollToItem(index)
    val size = layoutInfo.visibleItemsInfo.firstOrNull { it.index == index }?.size ?: return
    scrollToItem(index, (size * fraction).toInt())
}

@OptIn(ExperimentalMaterial3Api::class, FlowPreview::class)
@Composable
fun ReaderScreen(backend: Backend, navigator: Navigator, key: String, number: Int) {
    val context = LocalContext.current
    val prefs = remember { ReaderPrefs(context) }
    var translationId by remember(number) { mutableStateOf<String?>(null) }
    var showOriginal by remember { mutableStateOf(false) }
    val chapter = rememberLoader(backend, key, number, translationId) {
        call<ReaderView> { reader(key, number.toUInt(), translationId, showOriginal) }
    }
    val view = chapter.value
    // With no translation there is only the original to show.
    val original = showOriginal || (view != null && view.paragraphs.isEmpty())
    val (scope, snackbar) = rememberActions()
    val list = rememberLazyListState()
    var expanded by remember(number) { mutableStateOf(setOf<Int>()) }
    var menu by remember { mutableStateOf(false) }
    var translationsMenu by remember { mutableStateOf(false) }
    var positioned by remember(key, number) { mutableStateOf(false) }
    // The top bar slides away while reading down and comes back on any scroll up;
    // each chapter opens with it showing.
    val barState = remember(key, number) { TopAppBarState(-Float.MAX_VALUE, 0f, 0f) }
    val bar = TopAppBarDefaults.enterAlwaysScrollBehavior(
        state = barState,
        canScroll = { list.canScrollForward || list.canScrollBackward },
    )
    // The status bar goes and comes back with it (a swipe from the top edge shows it
    // for a moment), and always comes back on leaving the reader.
    val windowView = LocalView.current
    val systemBars = remember(windowView) {
        context.findActivity()?.window?.let { WindowCompat.getInsetsController(it, windowView) }
    }
    val barHidden by remember(barState) { derivedStateOf { barState.collapsedFraction >= 1f } }
    DisposableEffect(systemBars) {
        systemBars?.systemBarsBehavior = WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
        onDispose { systemBars?.show(WindowInsetsCompat.Type.statusBars()) }
    }
    LaunchedEffect(systemBars, barHidden) {
        if (barHidden) {
            systemBars?.hide(WindowInsetsCompat.Type.statusBars())
        } else {
            systemBars?.show(WindowInsetsCompat.Type.statusBars())
        }
    }

    // Go back to where the reader was, once per chapter.
    LaunchedEffect(view) {
        if (view == null || positioned) return@LaunchedEffect
        positioned = true
        view.resumeRow?.let { list.scrollToRow(it, view.resumeFraction) }
    }
    // Save the place a moment after scrolling stops.
    LaunchedEffect(view, original) {
        if (view == null) return@LaunchedEffect
        snapshotFlow { list.firstVisibleItemIndex to list.firstVisibleItemScrollOffset }
            .distinctUntilChanged()
            .debounce(800)
            .collect {
                val (row, fraction) = list.topRow()
                runCatching {
                    backend.perform {
                        savePosition(key, number.toUInt(), view.translationId, original, row.toUInt(), fraction)
                    }
                }
            }
    }

    fun flip() {
        val current = view ?: return
        if (current.paragraphs.isEmpty()) return
        val (row, fraction) = list.topRow()
        scope.act(snackbar) {
            val target = backend.call<RowPosition> {
                flip(key, number.toUInt(), current.translationId, original, row.toUInt(), fraction)
            }
            showOriginal = !original
            list.scrollToRow(target.row, target.fraction)
        }
    }

    Scaffold(
        modifier = Modifier.nestedScroll(bar.nestedScrollConnection),
        topBar = {
            TopAppBar(
                scrollBehavior = bar,
                // Only the status bar's height on top, not a camera cutout's, so that with
                // both bars hidden the text reaches the top of the screen.
                windowInsets = WindowInsets.statusBars
                    .union(WindowInsets.displayCutout.only(WindowInsetsSides.Horizontal))
                    .only(WindowInsetsSides.Top + WindowInsetsSides.Horizontal),
                navigationIcon = { BackButton { navigator.back() } },
                title = {
                    Column {
                        Text(
                            view?.let { if (original) it.title else it.translatedTitle ?: it.title } ?: "",
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                        Text(
                            view?.let { "${it.novelTitle} · chapter ${it.number}" } ?: "",
                            style = MaterialTheme.typography.labelMedium,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                },
                actions = {
                    if (view != null && view.paragraphs.isNotEmpty()) {
                        IconButton(onClick = ::flip) {
                            Icon(
                                Icons.Outlined.Translate,
                                contentDescription = if (original) "Show translation" else "Show original",
                            )
                        }
                    }
                    IconButton(onClick = { menu = true }) { Icon(Icons.Outlined.MoreVert, contentDescription = "More") }
                    DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
                        DropdownMenuItem(text = { Text("Larger text") }, onClick = { prefs.fontSize(prefs.fontSize + 2) })
                        DropdownMenuItem(text = { Text("Smaller text") }, onClick = { prefs.fontSize(prefs.fontSize - 2) })
                        DropdownMenuItem(
                            text = { Text(if (prefs.serif) "Sans-serif font" else "Serif font") },
                            onClick = { prefs.serif(!prefs.serif) },
                        )
                        if ((view?.translations?.size ?: 0) > 1) {
                            HorizontalDivider()
                            DropdownMenuItem(
                                text = { Text("Other translations…") },
                                onClick = { menu = false; translationsMenu = true },
                            )
                        }
                    }
                    DropdownMenu(expanded = translationsMenu, onDismissRequest = { translationsMenu = false }) {
                        view?.translations?.forEach { option ->
                            DropdownMenuItem(
                                text = {
                                    Text(
                                        (if (option.shown) "✓ " else "") + option.model + " · " +
                                            DateFormat.getDateInstance(DateFormat.MEDIUM).format(Date(option.createdMs)),
                                    )
                                },
                                onClick = {
                                    translationsMenu = false
                                    scope.act(snackbar, then = { translationId = option.id }) {
                                        backend.perform { preferTranslation(key, number.toUInt(), option.id) }
                                    }
                                },
                            )
                        }
                    }
                },
            )
        },
        snackbarHost = { SnackbarHost(snackbar) },
    ) { padding ->
        Loaded(chapter, Modifier.padding(padding)) { chapterView ->
            val style = MaterialTheme.typography.bodyLarge.copy(
                fontSize = prefs.fontSize.sp,
                lineHeight = 1.6.em,
                fontFamily = if (prefs.serif) FontFamily.Serif else FontFamily.SansSerif,
            )
            LazyColumn(
                state = list,
                modifier = Modifier.fillMaxSize().padding(padding),
                contentPadding = PaddingValues(horizontal = 20.dp, vertical = 16.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
            ) {
                item {
                    Text(
                        if (original) chapterView.title else chapterView.translatedTitle ?: chapterView.title,
                        style = MaterialTheme.typography.headlineSmall,
                        modifier = Modifier.widthIn(max = 720.dp).fillMaxWidth().padding(bottom = 16.dp),
                    )
                }
                if (original) {
                    itemsIndexed(chapterView.original) { _, line ->
                        Text(
                            line.text,
                            style = style,
                            modifier = Modifier.widthIn(max = 720.dp).fillMaxWidth().padding(bottom = 12.dp),
                        )
                    }
                } else {
                    itemsIndexed(chapterView.paragraphs) { index, paragraph ->
                        Column(
                            Modifier.widthIn(max = 720.dp).fillMaxWidth()
                                .clickable(enabled = paragraph.original.isNotEmpty()) {
                                    expanded = if (index in expanded) expanded - index else expanded + index
                                }
                                .padding(bottom = 12.dp),
                        ) {
                            Text(paragraph.text, style = style)
                            if (index in expanded) {
                                paragraph.original.forEach {
                                    Text(
                                        it,
                                        style = style.copy(fontSize = (prefs.fontSize - 2).sp),
                                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                                        modifier = Modifier.padding(top = 4.dp),
                                    )
                                }
                            }
                        }
                    }
                }
                item {
                    Row(
                        Modifier.widthIn(max = 720.dp).fillMaxWidth().padding(vertical = 24.dp),
                        horizontalArrangement = Arrangement.SpaceBetween,
                    ) {
                        OutlinedButton(
                            enabled = chapterView.previous != null,
                            onClick = { chapterView.previous?.let { navigator.replace(Screen.Reader(key, it)) } },
                        ) {
                            Icon(Icons.AutoMirrored.Outlined.NavigateBefore, contentDescription = null)
                            Text("Previous")
                        }
                        OutlinedButton(
                            enabled = chapterView.next != null,
                            onClick = { chapterView.next?.let { navigator.replace(Screen.Reader(key, it)) } },
                        ) {
                            Text("Next")
                            Icon(Icons.AutoMirrored.Outlined.NavigateNext, contentDescription = null)
                        }
                    }
                }
            }
        }
    }
}
