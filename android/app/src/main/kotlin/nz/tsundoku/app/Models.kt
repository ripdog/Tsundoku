package nz.tsundoku.app

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable

// The views `tsundoku-app` returns as JSON. Field names follow the Rust structs.

@Serializable
data class ReadingPosition(val number: Int, val paragraph: Int, val fraction: Float)

@Serializable
data class NovelView(
    val key: String,
    val site: String,
    @SerialName("source_id") val sourceId: String,
    val title: String? = null,
    @SerialName("translated_title") val translatedTitle: String? = null,
    @SerialName("source_url") val sourceUrl: String? = null,
    val chapters: Int,
    val translated: Int,
    val position: ReadingPosition? = null,
) {
    val displayTitle: String get() = translatedTitle ?: title ?: key
}

@Serializable
data class ChapterItem(
    val number: Int,
    val title: String,
    @SerialName("translated_title") val translatedTitle: String? = null,
    val translations: Int,
)

@Serializable
data class NovelDetail(val novel: NovelView, val chapters: List<ChapterItem>)

@Serializable
data class SourceLine(val index: Int, val text: String)

@Serializable
data class ParagraphView(val text: String, val original: List<String>)

@Serializable
data class TranslationOption(
    val id: String,
    val model: String,
    @SerialName("created_ms") val createdMs: Long,
    val shown: Boolean,
)

@Serializable
data class ReaderView(
    @SerialName("novel_key") val novelKey: String,
    @SerialName("novel_title") val novelTitle: String,
    @SerialName("novel_url") val novelUrl: String? = null,
    val number: Int,
    val title: String,
    val original: List<SourceLine>,
    @SerialName("translation_id") val translationId: String? = null,
    @SerialName("translated_title") val translatedTitle: String? = null,
    val paragraphs: List<ParagraphView>,
    val translations: List<TranslationOption>,
    val previous: Int? = null,
    val next: Int? = null,
    @SerialName("resume_row") val resumeRow: Int? = null,
    @SerialName("resume_fraction") val resumeFraction: Float = 0f,
)

@Serializable
data class RowPosition(val row: Int, val fraction: Float)

@Serializable
data class NameView(
    val original: String,
    val english: String,
    val part: String,
    val votes: Int,
    val manual: Boolean,
)

@Serializable
data class ScoutOptions(val enabled: Boolean = true, val limit: Int? = null, val review: Boolean = true)

@Serializable
data class JobSpec(
    val url: String = "",
    val start: Int? = null,
    val end: Int? = null,
    val scout: ScoutOptions = ScoutOptions(),
    val retranslate: Boolean = false,
)

@Serializable
data class StatusNotice(val error: Boolean, val message: String)

@Serializable
data class JobStatus(
    val phase: String? = null,
    @SerialName("novel_title") val novelTitle: String? = null,
    val activity: String = "",
    val done: Int = 0,
    val total: Int = 0,
    val workers: Map<String, String> = emptyMap(),
    val notices: List<StatusNotice> = emptyList(),
    @SerialName("review_file") val reviewFile: String? = null,
    @SerialName("review_error") val reviewError: String? = null,
)

@Serializable
data class JobEntry(
    val id: Long,
    val spec: JobSpec,
    /** waiting, held, running, paused, needs_review, done, failed or cancelled. */
    val state: String,
    val title: String? = null,
    val error: String? = null,
    @SerialName("chapters_downloaded") val chaptersDownloaded: Int = 0,
    @SerialName("chapters_translated") val chaptersTranslated: Int = 0,
    val status: JobStatus = JobStatus(),
) {
    val displayTitle: String get() = title ?: status.novelTitle ?: spec.url
    val active: Boolean get() = state in setOf("waiting", "running", "needs_review")
    val finished: Boolean get() = state in setOf("done", "failed", "cancelled")
}

@Serializable
data class JobRequest(
    val url: String,
    val start: Int? = null,
    val end: Int? = null,
    val scout: Boolean = true,
    val review: Boolean = true,
    val retranslate: Boolean = false,
)

@Serializable
data class ReviewRow(val original: String, val english: String, val part: String)

@Serializable
data class SyncStatus(
    val configured: Boolean,
    val relay: String? = null,
    @SerialName("relay_fingerprint") val relayFingerprint: String? = null,
    @SerialName("device_name") val deviceName: String? = null,
    val device: String? = null,
    /** keyring, file or wrapped. */
    val keys: String? = null,
    /** connecting, syncing, idle, offline or off. */
    val state: String,
    @SerialName("last_sync_ms") val lastSyncMs: Long? = null,
    val error: String? = null,
)

@Serializable
data class JoinResult(
    /** paired, new_vault or needs_recovery. */
    val kind: String,
    val done: Boolean,
)

@Serializable
data class PairingCode(val code: String, @SerialName("expires_ms") val expiresMs: Long)

@Serializable
data class DeviceView(
    val fingerprint: String,
    val short: String,
    val name: String,
    @SerialName("last_seen_ms") val lastSeenMs: Long,
    @SerialName("this_device") val thisDevice: Boolean,
)
