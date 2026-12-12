package nz.tsundoku.app

import android.app.Activity
import android.content.Context
import android.content.ContextWrapper
import android.text.format.DateUtils
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch

/** Data a screen loads from the backend. */
sealed interface Load<out T> {
    data object Loading : Load<Nothing>
    data class Loaded<T>(val value: T) : Load<T>
    data class Failed(val message: String) : Load<Nothing>
}

/** A loaded value that reloads when [keys] change or the backend reports one of [refreshOn]. */
class Loader<T>(initial: Load<T>) {
    var state by mutableStateOf(initial)
        internal set
    internal var generation by mutableIntStateOf(0)

    /** Loads again. */
    fun reload() {
        generation++
    }

    val value: T? get() = (state as? Load.Loaded)?.value
}

@Composable
fun <T> rememberLoader(
    backend: Backend,
    vararg keys: Any?,
    refreshOn: Set<Change> = emptySet(),
    load: suspend Backend.() -> T,
): Loader<T> {
    val loader = remember(*keys) { Loader<T>(Load.Loading) }
    LaunchedEffect(loader, loader.generation) {
        loader.state = try {
            Load.Loaded(backend.load())
        } catch (error: BackendException) {
            Load.Failed(error.message ?: "Failed")
        }
    }
    if (refreshOn.isNotEmpty()) {
        LaunchedEffect(loader) {
            backend.events.collect { if (it in refreshOn) loader.reload() }
        }
    }
    return loader
}

/** Shows [loader]'s value, or a spinner, or the error. */
@Composable
fun <T> Loaded(loader: Loader<T>, modifier: Modifier = Modifier, content: @Composable (T) -> Unit) {
    when (val state = loader.state) {
        Load.Loading -> Box(modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
            CircularProgressIndicator()
        }
        is Load.Failed -> Message(
            title = "Something went wrong",
            text = state.message,
            modifier = modifier,
            action = "Try again" to { loader.reload() },
        )
        is Load.Loaded -> content(state.value)
    }
}

/** A centred message, for empty and error states. */
@Composable
fun Message(
    title: String,
    text: String,
    modifier: Modifier = Modifier,
    icon: ImageVector? = null,
    action: Pair<String, () -> Unit>? = null,
) {
    Column(
        modifier.fillMaxSize().padding(32.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp, Alignment.CenterVertically),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        icon?.let {
            Icon(it, contentDescription = null, tint = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        Text(title, style = MaterialTheme.typography.titleMedium, textAlign = TextAlign.Center)
        Text(
            text,
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            textAlign = TextAlign.Center,
        )
        action?.let { (label, onClick) -> TextButton(onClick = onClick) { Text(label) } }
    }
}

@Composable
fun BackButton(onClick: () -> Unit) {
    IconButton(onClick = onClick) {
        Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = "Back")
    }
}

/** Runs a backend action, reporting a failure (and optionally success) in a snackbar. */
fun CoroutineScope.act(
    snackbar: SnackbarHostState,
    success: String? = null,
    then: () -> Unit = {},
    work: suspend () -> Unit,
) {
    launch {
        try {
            work()
            success?.let { launch { snackbar.showSnackbar(it) } }
            then()
        } catch (error: BackendException) {
            snackbar.showSnackbar(error.message ?: "Failed")
        }
    }
}

@Composable
fun rememberActions(): Pair<CoroutineScope, SnackbarHostState> =
    rememberCoroutineScope() to remember { SnackbarHostState() }

/** "5 minutes ago" and the like. */
fun relativeTime(ms: Long?): String = when {
    ms == null || ms <= 0 -> "never"
    // Clocks differ a little between devices; don't say "in 0 minutes".
    kotlin.math.abs(System.currentTimeMillis() - ms) < 60_000 -> "just now"
    else -> DateUtils.getRelativeTimeSpanString(ms, System.currentTimeMillis(), DateUtils.MINUTE_IN_MILLIS).toString()
}

/** Site names as the library writes them. */
fun siteName(site: String): String = when (site) {
    "syosetu" -> "Syosetu"
    "kakuyomu" -> "Kakuyomu"
    "pixiv" -> "Pixiv"
    "novelpia" -> "Novelpia"
    else -> site
}

/** The activity a composable's context belongs to. */
tailrec fun Context.findActivity(): Activity? = when (this) {
    is Activity -> this
    is ContextWrapper -> baseContext.findActivity()
    else -> null
}
