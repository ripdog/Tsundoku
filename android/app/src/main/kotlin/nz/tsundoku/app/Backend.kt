package nz.tsundoku.app

import android.content.Context
import android.os.Build
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.boolean
import kotlinx.serialization.json.decodeFromJsonElement
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import uniffi.tsundoku_ffi.AppListener
import uniffi.tsundoku_ffi.Tsundoku
import uniffi.tsundoku_ffi.TsundokuException

/** Something the Rust side says changed. */
enum class Change { Queue, Library, Sync, Settings }

/** A failed call, with the message from Rust. */
class BackendException(message: String) : Exception(message)

/** Whether the Rust side has started. */
sealed interface BackendState {
    data object Starting : BackendState
    data class Ready(val backend: Backend) : BackendState
    data class Failed(val message: String) : BackendState
}

/**
 * The app's one connection to the Rust core. Every call runs on [Dispatchers.IO]
 * and decodes the JSON envelope `{"ok":true,"value":…}` / `{"ok":false,"error":…}`.
 */
class Backend private constructor(val core: Tsundoku, private val changes: MutableSharedFlow<Change>) {
    /** Changes, for screens to refresh on. */
    val events: SharedFlow<Change> = changes.asSharedFlow()

    val json = Json { ignoreUnknownKeys = true; explicitNulls = false; encodeDefaults = true }

    /** Runs [call] off the main thread and decodes its value as [T]. */
    suspend inline fun <reified T> call(crossinline call: Tsundoku.() -> String): T {
        val element = raw(call)
        return json.decodeFromJsonElement(element)
    }

    /** Runs [call] off the main thread; returns the envelope's value. */
    suspend inline fun raw(crossinline call: Tsundoku.() -> String): JsonElement {
        val text = withContext(Dispatchers.IO) { core.call() }
        val envelope = json.parseToJsonElement(text).jsonObject
        if (envelope["ok"]?.jsonPrimitive?.boolean == true) {
            return envelope["value"] ?: JsonObject(emptyMap())
        }
        throw BackendException(envelope["error"]?.jsonPrimitive?.content ?: "Unknown error")
    }

    /** Runs a call whose value doesn't matter. */
    suspend inline fun perform(crossinline call: Tsundoku.() -> String) {
        raw(call)
    }

    inline fun <reified T> encode(value: T): String = json.encodeToString(value)

    companion object {
        private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
        private val mutableState = MutableStateFlow<BackendState>(BackendState.Starting)

        /** The backend once it has started. */
        val state: StateFlow<BackendState> = mutableState.asStateFlow()

        /** Starts the Rust core once, in the app's private storage. */
        fun start(context: Context) {
            if (mutableState.value !is BackendState.Starting) return
            val app = context.applicationContext
            scope.launch {
                val changes = MutableSharedFlow<Change>(extraBufferCapacity = 64)
                val listener = object : AppListener {
                    override fun queueChanged() { changes.tryEmit(Change.Queue) }
                    override fun libraryChanged() { changes.tryEmit(Change.Library) }
                    override fun syncChanged() { changes.tryEmit(Change.Sync) }
                    override fun settingsChanged() { changes.tryEmit(Change.Settings) }
                }
                mutableState.value = try {
                    val core = Tsundoku(
                        configDir = app.filesDir.resolve("config").absolutePath,
                        dataDir = app.filesDir.resolve("data").absolutePath,
                        deviceName = Build.MODEL ?: "Android",
                        listener = listener,
                        keyWrapper = KeystoreWrapper(),
                    )
                    val backend = Backend(core, changes)
                    // Keep jobs alive while the app is in the background.
                    backend.events.collectJobs(app)
                    BackendState.Ready(backend)
                } catch (error: TsundokuException) {
                    BackendState.Failed(error.message ?: "Tsundoku could not start")
                } catch (error: Throwable) {
                    BackendState.Failed("Tsundoku could not start: ${error.message ?: error}")
                }
            }
        }

        private fun SharedFlow<Change>.collectJobs(context: Context) {
            scope.launch {
                JobService.update(context)
                collect { if (it == Change.Queue) JobService.update(context) }
            }
        }
    }
}
