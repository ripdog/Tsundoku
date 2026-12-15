package nz.tsundoku.app

import android.content.Context
import androidx.compose.animation.core.Spring
import androidx.compose.animation.core.animate
import androidx.compose.animation.core.spring
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.displayCutout
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsTopHeight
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
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.input.nestedscroll.NestedScrollConnection
import androidx.compose.ui.input.nestedscroll.NestedScrollSource
import androidx.compose.ui.input.nestedscroll.nestedScroll
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.Velocity
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.em
import androidx.compose.ui.unit.sp
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import java.text.DateFormat
import java.util.Date
import kotlin.math.roundToInt
import kotlinx.coroutines.FlowPreview
import kotlinx.coroutines.flow.debounce
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.filter
import kotlinx.coroutines.flow.sample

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

/** How far the reader scrolls back up, in one go, before the top bar comes back. */
private val REVEAL_AFTER = 120.dp

/**
 * The reader's top bar, which scrolls off the top while reading down. Scrolling back up
 * moves through the text first, and only past [revealAfterPx] in one gesture (or at the top
 * of the chapter) does the bar scroll back in, so a jitter or a short look back leaves it
 * hidden. It moves with the text, and settles fully shown or hidden when the finger lifts.
 */
@Stable
private class HidingBar(private val revealAfterPx: Float, private val canScroll: () -> Boolean) {
    /** The bar's full height, set when it is measured. */
    var heightPx = 0f

    /** How far the bar has scrolled off the top: 0 is shown, -[heightPx] hidden. */
    var offset by mutableFloatStateOf(0f)
        private set

    val hidden: Boolean get() = heightPx > 0f && offset <= -heightPx

    /** Scrolled up so far in this gesture, since it last went down. */
    private var upward = 0f

    /** The bar last moved because the reader went back up past the threshold. */
    private var revealing = false

    /** Counts scrolls, so a settling animation stops once a new gesture moves the bar. */
    private var scrolls = 0

    /** Moves the bar by [dy] (negative hides it); returns how far it actually moved. */
    private fun move(dy: Float): Float {
        val before = offset
        offset = (offset + dy).coerceIn(-heightPx, 0f)
        return offset - before
    }

    val connection = object : NestedScrollConnection {
        override fun onPreScroll(available: Offset, source: NestedScrollSource): Offset {
            scrolls++
            if (!canScroll()) return Offset.Zero
            val dy = available.y
            if (dy < 0f) {
                // Reading on: the bar goes first, then the text.
                upward = 0f
                revealing = false
                return Offset(0f, move(dy))
            }
            if (dy > 0f && offset < 0f) {
                // Going back: only what is past the threshold moves the bar.
                val past = (upward + dy - revealAfterPx).coerceAtLeast(0f) - (upward - revealAfterPx).coerceAtLeast(0f)
                upward += dy
                if (past > 0f) {
                    revealing = true
                    return Offset(0f, move(past))
                }
            }
            return Offset.Zero
        }

        override fun onPostScroll(consumed: Offset, available: Offset, source: NestedScrollSource): Offset {
            // At the top of the chapter there is no text left to go back through.
            if (available.y > 0f && offset < 0f) {
                revealing = true
                return Offset(0f, move(available.y))
            }
            return Offset.Zero
        }

        override suspend fun onPostFling(consumed: Velocity, available: Velocity): Velocity {
            upward = 0f
            val target = if (revealing || offset > -heightPx / 2) 0f else -heightPx
            revealing = false
            if (heightPx > 0f && offset != target) {
                val at = scrolls
                animate(offset, target, animationSpec = spring(stiffness = Spring.StiffnessMediumLow)) { value, _ ->
                    if (scrolls == at) offset = value
                }
            }
            return Velocity.Zero
        }
    }
}

/** Lays [content] out at its full height, showing what of it [bar] hasn't scrolled off the top. */
@Composable
private fun SlidingBar(bar: HidingBar, content: @Composable () -> Unit) {
    Layout(content, Modifier.clipToBounds()) { measurables, constraints ->
        val placeable = measurables.first().measure(constraints.copy(minHeight = 0, maxHeight = Constraints.Infinity))
        bar.heightPx = placeable.height.toFloat()
        val shown = (placeable.height + bar.offset).roundToInt().coerceIn(0, placeable.height)
        layout(placeable.width, shown) { placeable.place(0, shown - placeable.height) }
    }
}

@OptIn(ExperimentalMaterial3Api::class, FlowPreview::class)
@Composable
fun ReaderScreen(backend: Backend, navigator: Navigator, key: String, number: Int, startOriginal: Boolean = false) {
    val context = LocalContext.current
    val prefs = remember { ReaderPrefs(context) }
    var translationId by remember(number) { mutableStateOf<String?>(null) }
    var showOriginal by remember { mutableStateOf(startOriginal) }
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
    val untranslated = view != null && view.paragraphs.isEmpty()
    // Also found again when a translation arrives, which changes the rows.
    var positioned by remember(key, number, untranslated) { mutableStateOf(false) }
    // The top bar scrolls away while reading down and back in after a deliberate scroll up;
    // each chapter opens with it showing.
    val revealAfter = with(LocalDensity.current) { REVEAL_AFTER.toPx() }
    val bar = remember(key, number, revealAfter) {
        HidingBar(revealAfter) { list.canScrollForward || list.canScrollBackward }
    }
    val barColors = TopAppBarDefaults.topAppBarColors()
    // The status bar goes and comes back with it (a swipe from the top edge shows it
    // for a moment), and always comes back on leaving the reader.
    val windowView = LocalView.current
    val systemBars = remember(windowView) {
        context.findActivity()?.window?.let { WindowCompat.getInsetsController(it, windowView) }
    }
    val barHidden by remember(bar) { derivedStateOf { bar.hidden } }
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

    // Reading the last translated chapter may start translating the next one.
    LaunchedEffect(view?.translationId) {
        if (view?.translationId == null) return@LaunchedEffect
        runCatching { backend.perform { chapterOpened(key, number.toUInt()) } }
    }
    // Show the translation of an untranslated chapter once a job has made it.
    LaunchedEffect(chapter, untranslated) {
        if (!untranslated) return@LaunchedEffect
        backend.events
            .filter { it == Change.Queue || it == Change.Library }
            .sample(1000)
            .collect { chapter.reload() }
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
        modifier = Modifier.nestedScroll(bar.connection),
        topBar = {
            // Only the status bar's height on top, not a camera cutout's, so that with both
            // bars hidden the text reaches the top of the screen. The bar slides out from
            // under the status bar rather than squeezing.
            Column(Modifier.background(barColors.containerColor)) {
                Spacer(Modifier.windowInsetsTopHeight(WindowInsets.statusBars))
                SlidingBar(bar) {
                    TopAppBar(
                        colors = barColors,
                        windowInsets = WindowInsets.displayCutout.only(WindowInsetsSides.Horizontal),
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
                }
            }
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
                // One item, so that a paragraph's row is always its index less one.
                item {
                    Column(Modifier.widthIn(max = 720.dp).fillMaxWidth().padding(bottom = 16.dp)) {
                        if (chapterView.paragraphs.isEmpty()) {
                            Text(
                                if (chapterView.translationComing) {
                                    "This chapter is being translated. The translation will appear here when it is ready."
                                } else {
                                    "This chapter is not translated yet."
                                },
                                style = MaterialTheme.typography.bodyMedium,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                modifier = Modifier.padding(bottom = 16.dp),
                            )
                        }
                        Text(
                            if (original) chapterView.title else chapterView.translatedTitle ?: chapterView.title,
                            style = MaterialTheme.typography.headlineSmall,
                        )
                    }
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
                            onClick = { chapterView.previous?.let { navigator.replace(Screen.Reader(key, it, showOriginal)) } },
                        ) {
                            Icon(Icons.AutoMirrored.Outlined.NavigateBefore, contentDescription = null)
                            Text("Previous")
                        }
                        OutlinedButton(
                            enabled = chapterView.next != null,
                            onClick = { chapterView.next?.let { navigator.replace(Screen.Reader(key, it, showOriginal)) } },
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
