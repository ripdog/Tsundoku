package nz.tsundoku.app

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import android.util.Log
import androidx.core.app.NotificationCompat
import androidx.core.app.ServiceCompat
import androidx.core.content.ContextCompat
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.filter
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull

/**
 * Keeps the process alive while jobs run, with a notification showing progress.
 * The jobs themselves run in the Rust core; this service only holds the app in the
 * foreground and stops itself once nothing is left to do.
 */
class JobService : Service() {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main)
    private var watcher: Job? = null

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        running = true
        ServiceCompat.startForeground(
            this,
            NOTIFICATION_ID,
            notification(getString(R.string.app_name), "Starting…", null),
            if (Build.VERSION.SDK_INT >= 34) ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE else 0,
        )
        if (watcher == null) watcher = scope.launch { watch() }
        return START_NOT_STICKY
    }

    private suspend fun watch() {
        val backend = (Backend.state.value as? BackendState.Ready)?.backend ?: return stop()
        val manager = getSystemService(NotificationManager::class.java)
        while (true) {
            val jobs = runCatching { backend.call<List<JobEntry>> { jobs() } }.getOrNull() ?: return stop()
            val current = jobs.firstOrNull { it.state == "running" || it.state == "needs_review" }
            val waiting = jobs.count { it.state == "waiting" }
            if (current == null && waiting == 0) return stop()
            val text = when {
                current == null -> "$waiting waiting"
                current.state == "needs_review" -> "Waiting for you to review names"
                else -> current.status.activity.ifEmpty { "Working" } +
                    if (waiting > 0) " · $waiting more waiting" else ""
            }
            val progress = current?.status?.takeIf { it.total > 0 }?.let { it.done to it.total }
            manager.notify(NOTIFICATION_ID, notification(current?.displayTitle ?: "Jobs", text, progress))
            // Refresh on the next queue change, but at most twice a second.
            withTimeoutOrNull(30_000) { backend.events.filter { it == Change.Queue }.first() }
            delay(500)
        }
    }

    private fun stop() {
        running = false
        ServiceCompat.stopForeground(this, ServiceCompat.STOP_FOREGROUND_REMOVE)
        stopSelf()
    }

    override fun onDestroy() {
        running = false
        scope.cancel()
        super.onDestroy()
    }

    private fun notification(title: String, text: String, progress: Pair<Int, Int>?): Notification {
        val open = PendingIntent.getActivity(
            this,
            0,
            Intent(this, MainActivity::class.java).putExtra(MainActivity.EXTRA_SECTION, "jobs"),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        return NotificationCompat.Builder(this, CHANNEL)
            .setSmallIcon(R.drawable.ic_notification)
            .setContentTitle(title)
            .setContentText(text)
            .setContentIntent(open)
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setSilent(true)
            .setForegroundServiceBehavior(NotificationCompat.FOREGROUND_SERVICE_IMMEDIATE)
            .apply { progress?.let { (done, total) -> setProgress(total, done, false) } }
            .build()
    }

    companion object {
        private const val CHANNEL = "jobs"
        private const val NOTIFICATION_ID = 1

        @Volatile
        private var running = false

        /** Starts the service if a job is waiting or running and it isn't up yet. */
        suspend fun update(context: Context) {
            if (running) return
            val backend = (Backend.state.value as? BackendState.Ready)?.backend ?: return
            val jobs = runCatching { backend.call<List<JobEntry>> { jobs() } }.getOrNull() ?: return
            if (jobs.none { it.active }) return
            createChannel(context)
            try {
                ContextCompat.startForegroundService(context, Intent(context, JobService::class.java))
                running = true
            } catch (error: IllegalStateException) {
                // Not allowed from the background; the next change in the foreground retries.
                Log.w("Tsundoku", "Could not start the job service: $error")
            }
        }

        private fun createChannel(context: Context) {
            val channel = NotificationChannel(
                CHANNEL,
                context.getString(R.string.jobs_channel),
                NotificationManager.IMPORTANCE_LOW,
            ).apply { description = context.getString(R.string.jobs_channel_description) }
            context.getSystemService(NotificationManager::class.java).createNotificationChannel(channel)
        }
    }
}
