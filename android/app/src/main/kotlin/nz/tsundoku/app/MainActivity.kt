package nz.tsundoku.app

import android.content.Intent
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.BackHandler
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.LibraryBooks
import androidx.compose.material.icons.outlined.Settings
import androidx.compose.material.icons.outlined.Sync
import androidx.compose.material.icons.outlined.TaskAlt
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.adaptive.navigationsuite.NavigationSuiteScaffold
import androidx.compose.material3.dynamicDarkColorScheme
import androidx.compose.material3.dynamicLightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.key
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshots.SnapshotStateList
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle

/** The four top-level sections. */
enum class Section(val label: String, val icon: ImageVector) {
    Library("Library", Icons.AutoMirrored.Outlined.LibraryBooks),
    Jobs("Jobs", Icons.Outlined.TaskAlt),
    Sync("Sync", Icons.Outlined.Sync),
    Settings("Settings", Icons.Outlined.Settings),
}

/** A screen pushed on top of a section. */
sealed interface Screen {
    data class Novel(val key: String) : Screen
    /** A chapter; [original] starts in the original language. */
    data class Reader(val key: String, val number: Int, val original: Boolean = false) : Screen
    data class Names(val key: String) : Screen
    data class Review(val jobId: Long) : Screen
    data class Login(val site: LoginSite) : Screen
}

/** Where the app is: a section, and screens pushed over it. */
class Navigator(initial: Section) {
    var section by mutableStateOf(initial)
        private set
    val stack: SnapshotStateList<Screen> = mutableStateListOf()

    fun show(section: Section) {
        this.section = section
        stack.clear()
    }

    fun push(screen: Screen) {
        stack.add(screen)
    }

    /** Replaces the top screen (moving between chapters, say). */
    fun replace(screen: Screen) {
        if (stack.isNotEmpty()) stack.removeAt(stack.lastIndex)
        stack.add(screen)
    }

    fun back(): Boolean {
        if (stack.isEmpty()) return false
        stack.removeAt(stack.lastIndex)
        return true
    }
}

class MainActivity : ComponentActivity() {
    private var startSection by mutableStateOf(Section.Library)

    override fun onCreate(savedInstanceState: Bundle?) {
        enableEdgeToEdge()
        super.onCreate(savedInstanceState)
        Backend.start(this)
        AppLock.init(this)
        startSection = sectionFrom(intent)
        setContent {
            TsundokuTheme {
                // With the app lock on, the recent apps list shows no picture of the screen.
                val lockOn = AppLock.enabled
                SideEffect { setRecentsScreenshotEnabled(!lockOn) }
                LockGate { App(startSection) }
            }
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        startSection = sectionFrom(intent)
    }

    private fun sectionFrom(intent: Intent?): Section =
        Section.entries.firstOrNull { it.name.equals(intent?.getStringExtra(EXTRA_SECTION), ignoreCase = true) }
            ?: Section.Library

    companion object {
        const val EXTRA_SECTION = "section"
    }
}

@Composable
fun TsundokuTheme(content: @Composable () -> Unit) {
    val context = LocalContext.current
    val dark = isSystemInDarkTheme()
    val colors = when {
        dark -> dynamicDarkColorScheme(context)
        else -> dynamicLightColorScheme(context)
    }
    MaterialTheme(colorScheme = colors, content = content)
}

@Composable
private fun App(startSection: Section) {
    val state by Backend.state.collectAsStateWithLifecycle()
    when (val current = state) {
        BackendState.Starting -> Centered { CircularProgressIndicator() }
        is BackendState.Failed -> Centered {
            Text("Tsundoku could not start", style = MaterialTheme.typography.titleMedium)
            Text(current.message, style = MaterialTheme.typography.bodyMedium)
        }
        is BackendState.Ready -> Main(current.backend, startSection)
    }
}

@Composable
private fun Main(backend: Backend, startSection: Section) {
    val navigator = remember { Navigator(startSection) }
    LaunchedEffect(startSection) { if (navigator.section != startSection) navigator.show(startSection) }
    BackHandler(enabled = navigator.stack.isNotEmpty()) { navigator.back() }

    val top = navigator.stack.lastOrNull()
    if (top is Screen.Reader || top is Screen.Login) {
        // Full screen: no navigation bar while reading or logging in.
        Surface(Modifier.fillMaxSize()) { ScreenContent(backend, navigator, top) }
        return
    }
    NavigationSuiteScaffold(
        navigationSuiteItems = {
            Section.entries.forEach { section ->
                item(
                    selected = navigator.section == section,
                    onClick = { navigator.show(section) },
                    icon = { Icon(section.icon, contentDescription = null) },
                    label = { Text(section.label) },
                )
            }
        },
    ) {
        if (top != null) {
            ScreenContent(backend, navigator, top)
        } else {
            when (navigator.section) {
                Section.Library -> LibraryScreen(backend, navigator)
                Section.Jobs -> JobsScreen(backend, navigator)
                Section.Sync -> SyncScreen(backend)
                Section.Settings -> SettingsScreen(backend, navigator)
            }
        }
    }
}

@Composable
private fun ScreenContent(backend: Backend, navigator: Navigator, screen: Screen) {
    // A fresh state for each screen: moving to the next chapter starts at its top.
    key(screen) { ScreenBody(backend, navigator, screen) }
}

@Composable
private fun ScreenBody(backend: Backend, navigator: Navigator, screen: Screen) {
    when (screen) {
        is Screen.Novel -> NovelScreen(backend, navigator, screen.key)
        is Screen.Reader -> ReaderScreen(backend, navigator, screen.key, screen.number, screen.original)
        is Screen.Names -> NamesScreen(backend, navigator, screen.key)
        is Screen.Review -> ReviewScreen(backend, navigator, screen.jobId)
        is Screen.Login -> LoginScreen(backend, navigator, screen.site)
    }
}

@Composable
fun Centered(content: @Composable () -> Unit) {
    Surface(Modifier.fillMaxSize()) {
        Column(
            Modifier.fillMaxSize().padding(24.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp, Alignment.CenterVertically),
            horizontalAlignment = Alignment.CenterHorizontally,
        ) { content() }
    }
}
