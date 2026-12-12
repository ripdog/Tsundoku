package nz.tsundoku.app

import android.content.Context
import android.content.SharedPreferences
import android.hardware.biometrics.BiometricManager
import android.hardware.biometrics.BiometricManager.Authenticators.BIOMETRIC_WEAK
import android.util.Base64
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.lifecycle.DefaultLifecycleObserver
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.ProcessLifecycleOwner
import java.security.MessageDigest
import java.security.SecureRandom
import javax.crypto.SecretKeyFactory
import javax.crypto.spec.PBEKeySpec
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

/**
 * An optional password asked for when the app is opened, or comes back after being away
 * longer than a chosen time; a fingerprint or face may stand in for it. It has nothing to do
 * with sync's keys: it only keeps this device's screens from whoever picks the phone up.
 * Only a salted hash of the password is kept, in this device's preferences.
 */
object AppLock {
    /** How long the app may be away before it locks, and how the settings name it. */
    val timeouts: List<Pair<Long, String>> = listOf(
        0L to "Immediately",
        30_000L to "After 30 seconds",
        60_000L to "After 1 minute",
        5 * 60_000L to "After 5 minutes",
        15 * 60_000L to "After 15 minutes",
        60 * 60_000L to "After 1 hour",
    )

    private const val PREFS = "app_lock"
    private const val KEY_HASH = "hash"
    private const val KEY_SALT = "salt"
    private const val KEY_ITERATIONS = "iterations"
    private const val KEY_TIMEOUT = "timeout_ms"
    private const val KEY_LEFT = "left_at_ms"
    private const val KEY_BIOMETRICS = "biometrics"
    private const val ITERATIONS = 200_000
    private const val DEFAULT_TIMEOUT = 60_000L

    private lateinit var prefs: SharedPreferences

    /** A password is set. */
    var enabled by mutableStateOf(false)
        private set

    /** How long the app may be away before it locks. */
    var timeoutMs by mutableLongStateOf(DEFAULT_TIMEOUT)
        private set

    /** A fingerprint or face may unlock instead of the password. */
    var biometrics by mutableStateOf(false)
        private set

    /** The password must be entered before anything else is shown. */
    var locked by mutableStateOf(false)
        private set

    /** Counts the times the app came to the front, so the lock screen asks for a fingerprint each time. */
    var starts by mutableIntStateOf(0)
        private set

    /** Reads the settings and starts watching the app come and go. Call once, on the main thread. */
    fun init(context: Context) {
        if (::prefs.isInitialized) return
        prefs = context.applicationContext.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
        enabled = prefs.contains(KEY_HASH)
        timeoutMs = prefs.getLong(KEY_TIMEOUT, DEFAULT_TIMEOUT)
        biometrics = enabled && prefs.getBoolean(KEY_BIOMETRICS, false)
        // The whole app, not one activity: scanning a QR code or turning the phone
        // doesn't count as leaving.
        ProcessLifecycleOwner.get().lifecycle.addObserver(object : DefaultLifecycleObserver {
            override fun onStart(owner: LifecycleOwner) {
                starts++
                lockIfAway()
            }

            override fun onStop(owner: LifecycleOwner) {
                prefs.edit().putLong(KEY_LEFT, System.currentTimeMillis()).apply()
            }
        })
    }

    /**
     * Locks if the app has been away at least [timeoutMs]. The time it left is kept across
     * restarts, so a process the system stopped in the background doesn't skip the lock; with
     * no record of leaving (or a clock that went back) it locks.
     */
    private fun lockIfAway() {
        if (!enabled || locked) return
        val left = prefs.getLong(KEY_LEFT, 0L)
        val away = System.currentTimeMillis() - left
        if (left <= 0L || away < 0L || away >= timeoutMs) locked = true
    }

    /** Unlocks if [password] is the one set; returns whether it was. */
    suspend fun unlock(password: String): Boolean {
        if (!matches(password)) return false
        locked = false
        return true
    }

    /** Unlocks after a fingerprint or face was accepted. */
    fun unlockWithBiometrics() {
        if (biometrics) locked = false
    }

    /** Whether [password] is the one set (false when none is). */
    suspend fun matches(password: String): Boolean {
        val hash = prefs.getString(KEY_HASH, null)?.decoded() ?: return false
        val salt = prefs.getString(KEY_SALT, null)?.decoded() ?: return false
        val iterations = prefs.getInt(KEY_ITERATIONS, ITERATIONS)
        return MessageDigest.isEqual(hash, derive(password, salt, iterations))
    }

    /** Sets a new password, turning the lock on. The app stays unlocked. */
    suspend fun setPassword(password: String) {
        require(password.isNotEmpty()) { "The password is empty" }
        val salt = ByteArray(16).also { SecureRandom().nextBytes(it) }
        val hash = derive(password, salt, ITERATIONS)
        prefs.edit()
            .putString(KEY_HASH, hash.encoded())
            .putString(KEY_SALT, salt.encoded())
            .putInt(KEY_ITERATIONS, ITERATIONS)
            .apply()
        enabled = true
    }

    /** Turns the lock off, if [password] is the one set; returns whether it was. */
    suspend fun disable(password: String): Boolean {
        if (!matches(password)) return false
        prefs.edit().remove(KEY_HASH).remove(KEY_SALT).remove(KEY_ITERATIONS).remove(KEY_BIOMETRICS).apply()
        enabled = false
        biometrics = false
        locked = false
        return true
    }

    fun setTimeout(ms: Long) {
        timeoutMs = ms
        prefs.edit().putLong(KEY_TIMEOUT, ms).apply()
    }

    /** Lets a fingerprint or face unlock too (only while a password is set). */
    fun allowBiometrics(on: Boolean) {
        biometrics = on && enabled
        prefs.edit().putBoolean(KEY_BIOMETRICS, biometrics).apply()
    }

    /** The device has a fingerprint or face set up that can be used. */
    fun biometricsAvailable(context: Context): Boolean =
        context.getSystemService(BiometricManager::class.java)?.canAuthenticate(BIOMETRIC_WEAK) ==
            BiometricManager.BIOMETRIC_SUCCESS

    /** PBKDF2 is slow on purpose, so off the main thread. */
    private suspend fun derive(password: String, salt: ByteArray, iterations: Int): ByteArray =
        withContext(Dispatchers.Default) {
            val spec = PBEKeySpec(password.toCharArray(), salt, iterations, 256)
            try {
                SecretKeyFactory.getInstance("PBKDF2WithHmacSHA256").generateSecret(spec).encoded
            } finally {
                spec.clearPassword()
            }
        }

    private fun ByteArray.encoded(): String = Base64.encodeToString(this, Base64.NO_WRAP)

    private fun String.decoded(): ByteArray? = runCatching { Base64.decode(this, Base64.NO_WRAP) }.getOrNull()
}
