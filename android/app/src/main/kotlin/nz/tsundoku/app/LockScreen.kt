package nz.tsundoku.app

import android.app.Activity
import android.hardware.biometrics.BiometricManager.Authenticators.BIOMETRIC_WEAK
import android.hardware.biometrics.BiometricPrompt
import android.os.CancellationSignal
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Fingerprint
import androidx.compose.material.icons.outlined.Lock
import androidx.compose.material3.Button
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import kotlin.coroutines.resume
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.suspendCancellableCoroutine

/**
 * Shows [content], covered by the lock screen while [AppLock.locked]. What is underneath stays
 * composed, so unlocking goes back to the same screen and place.
 */
@Composable
fun LockGate(content: @Composable () -> Unit) {
    val locked = AppLock.locked
    Box(Modifier.fillMaxSize()) {
        // Hidden from TalkBack too while locked.
        Box(if (locked) Modifier.clearAndSetSemantics {} else Modifier) { content() }
        if (locked) LockScreen()
    }
}

/** How asking for a fingerprint or face ended. */
private sealed interface BiometricOutcome {
    data object Accepted : BiometricOutcome
    /** The reader chose the password, or put the prompt away. */
    data object Declined : BiometricOutcome
    data class Failed(val message: String) : BiometricOutcome
}

/** Asks for a fingerprint or face, with a way to fall back to the password. */
private suspend fun Activity.askForBiometrics(): BiometricOutcome = suspendCancellableCoroutine { result ->
    val signal = CancellationSignal()
    result.invokeOnCancellation { signal.cancel() }
    fun done(outcome: BiometricOutcome) {
        if (result.isActive) result.resume(outcome)
    }
    val prompt = BiometricPrompt.Builder(this)
        .setTitle("Unlock Tsundoku")
        .setAllowedAuthenticators(BIOMETRIC_WEAK)
        .setNegativeButton("Use password", mainExecutor) { _, _ -> done(BiometricOutcome.Declined) }
        .build()
    prompt.authenticate(
        signal,
        mainExecutor,
        object : BiometricPrompt.AuthenticationCallback() {
            override fun onAuthenticationSucceeded(outcome: BiometricPrompt.AuthenticationResult) =
                done(BiometricOutcome.Accepted)

            // A finger that doesn't match leaves the prompt up for another try (onAuthenticationFailed).
            override fun onAuthenticationError(code: Int, message: CharSequence) = done(
                when (code) {
                    BiometricPrompt.BIOMETRIC_ERROR_USER_CANCELED,
                    BiometricPrompt.BIOMETRIC_ERROR_CANCELED,
                    BiometricPrompt.BIOMETRIC_ERROR_NEGATIVE_BUTTON,
                    -> BiometricOutcome.Declined
                    else -> BiometricOutcome.Failed(message.toString())
                },
            )
        },
    )
}

@Composable
private fun LockScreen() {
    val context = LocalContext.current
    val activity = context.findActivity()
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    val scope = rememberCoroutineScope()
    val focus = remember { FocusRequester() }
    val keyboard = LocalSoftwareKeyboardController.current
    var password by remember { mutableStateOf("") }
    var note by remember { mutableStateOf<String?>(null) }
    var checking by remember { mutableStateOf(false) }
    var prompting by remember { mutableStateOf(false) }
    val available = remember { AppLock.biometricsAvailable(context) }
    val useBiometrics = AppLock.biometrics && available && activity != null

    // Back leaves the app, as home would, rather than going back underneath the lock.
    BackHandler { activity?.moveTaskToBack(true) }

    fun typePassword() {
        focus.requestFocus()
        keyboard?.show()
    }

    suspend fun promptForBiometrics() {
        val host = activity ?: return
        prompting = true
        val outcome = try {
            host.askForBiometrics()
        } finally {
            prompting = false
        }
        when (outcome) {
            BiometricOutcome.Accepted -> {
                keyboard?.hide()
                AppLock.unlockWithBiometrics()
            }
            BiometricOutcome.Declined -> typePassword()
            is BiometricOutcome.Failed -> {
                note = outcome.message
                typePassword()
            }
        }
    }

    // Each time the app comes to the front: a fingerprint if allowed, else the keyboard.
    LaunchedEffect(AppLock.starts) {
        lifecycle.currentStateFlow.first { it.isAtLeast(Lifecycle.State.RESUMED) }
        if (useBiometrics) promptForBiometrics() else typePassword()
    }

    fun submit() {
        if (password.isEmpty() || checking) return
        checking = true
        scope.launch {
            val unlocked = AppLock.unlock(password)
            checking = false
            if (unlocked) {
                keyboard?.hide()
            } else {
                note = "Wrong password"
                password = ""
            }
        }
    }

    Surface(Modifier.fillMaxSize()) {
        Column(
            Modifier.fillMaxSize().safeDrawingPadding().padding(32.dp),
            verticalArrangement = Arrangement.spacedBy(16.dp, Alignment.CenterVertically),
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            Icon(
                Icons.Outlined.Lock,
                contentDescription = null,
                modifier = Modifier.size(48.dp),
                tint = MaterialTheme.colorScheme.primary,
            )
            Text("Tsundoku is locked", style = MaterialTheme.typography.titleLarge)
            PasswordField(
                value = password,
                onValueChange = { password = it; note = null },
                label = "Password",
                error = note,
                onDone = ::submit,
                modifier = Modifier.focusRequester(focus).widthIn(max = 360.dp).fillMaxWidth(),
            )
            Button(enabled = password.isNotEmpty() && !checking, onClick = ::submit) { Text("Unlock") }
            if (useBiometrics) {
                OutlinedButton(enabled = !prompting, onClick = { scope.launch { promptForBiometrics() } }) {
                    Icon(Icons.Outlined.Fingerprint, contentDescription = null)
                    Text("Use fingerprint or face", Modifier.padding(start = 8.dp))
                }
            }
        }
    }
}

/** A single-line password field, with an error shown under it. */
@Composable
fun PasswordField(
    value: String,
    onValueChange: (String) -> Unit,
    label: String,
    modifier: Modifier = Modifier,
    error: String? = null,
    imeAction: ImeAction = ImeAction.Done,
    onDone: () -> Unit = {},
) {
    OutlinedTextField(
        value = value,
        onValueChange = onValueChange,
        label = { Text(label) },
        singleLine = true,
        isError = error != null,
        supportingText = if (error != null) {
            { Text(error) }
        } else {
            null
        },
        visualTransformation = PasswordVisualTransformation(),
        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password, imeAction = imeAction),
        keyboardActions = KeyboardActions(onDone = { onDone() }),
        modifier = modifier,
    )
}
