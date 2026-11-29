package app.homespace.android

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.DialogProperties
import uniffi.homespace_core.CoreClient
import uniffi.homespace_core.CoreException
import uniffi.homespace_core.EncryptionKey
import uniffi.homespace_core.EncryptionKeys
import uniffi.homespace_core.KeyFailure
import uniffi.homespace_core.LockKind
import uniffi.homespace_core.ProtectedInfo
import uniffi.homespace_core.ProtectionStage

internal const val LAST_KEY_TITLE = "Remove your last encryption key?"
internal const val LAST_KEY_RECOVERY_LEFT =
    "You have protected folders. Once this key is removed, only your recovery key can open them, " +
        "so make sure you still have it."

/** What removing an encryption key leaves to open the user's security-key folders. */
internal enum class LastKey {
    /** Only the recovery key opens them afterwards. */
    RECOVERY_LEFT,

    /** Nothing would open them, so the server refuses until they are unprotected. */
    NOTHING_LEFT,
}

/**
 * Whether [key] is the last encryption key that opens the user's security-key [folders]; null
 * when another one still does, or there are none. A phone opens them only beside a security key
 * or the recovery key, so without a recovery key only security keys count.
 */
internal fun lastKey(key: EncryptionKey, keys: EncryptionKeys, folders: List<ProtectedInfo>): LastKey? {
    if (folders.isEmpty()) return null
    val others = keys.keys.filter { it.id != key.id }
    return when {
        keys.recoveryKeyAddedAt != null -> if (others.isEmpty()) LastKey.RECOVERY_LEFT else null
        others.none { !it.onPhone } -> LastKey.NOTHING_LEFT
        else -> null
    }
}

/** The user's folders protected with their encryption keys. */
internal suspend fun keyFolders(client: CoreClient): List<ProtectedInfo> =
    client.protectedFolders().filter { it.lock == LockKind.SECURITY_KEY }

/**
 * Warns that [key] is the last one that opens the user's protected folders, with no recovery
 * key: removing it would lose them, so only removing their protection first is offered.
 * [phones]: the user has phones, which go with it.
 */
@Composable
internal fun LastKeyDialog(phones: Boolean, onUnprotect: () -> Unit, onDismiss: () -> Unit) {
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(LAST_KEY_TITLE) },
        text = {
            Text(
                "You have protected folders, and this is the last key that opens them. Without it, " +
                    "nobody can ever open them again and their files cannot be recovered. Do you want to " +
                    "remove the protection from all your folders? The key is removed once that is done." +
                    (if (phones) " Your phones go with it: a phone opens your folders only beside a security key or a recovery key." else ""),
            )
        },
        confirmButton = { TextButton(onClick = onUnprotect) { Text("Remove folder protection") } },
        dismissButton = { TextButton(onClick = onDismiss) { Text("Cancel") } },
    )
}

/** Where unprotecting every folder before removing the last key is. */
private sealed interface AllStep {
    data object Starting : AllStep
    data object Opening : AllStep
    data class Converting(val index: Int, val total: Int) : AllStep
    data object Removing : AllStep
}

/**
 * Removes the protection of every security-key folder, then the last encryption key [key]: the
 * key opens them all at once, then each folder's files are decrypted and uploaded in plain, with
 * the progress on screen. Stopped, it goes on where it was the next time. The screen stays on.
 */
@Composable
internal fun UnprotectAllDialog(
    client: CoreClient,
    key: EncryptionKey,
    keys: EncryptionKeys,
    onDone: () -> Unit,
    onStopped: (String?) -> Unit,
    onSessionEnded: () -> Unit,
) {
    val context = LocalContext.current
    val activity = remember(context) { context.activity() }
    val finder = remember(activity) { activity?.let(::KeyFinder) }
    val prompt = remember { KeyPrompt() }
    val progress = remember { ConversionProgress(decrypting = true) }
    val view = LocalView.current
    DisposableEffect(finder, view) {
        finder?.start()
        view.keepScreenOn = true
        onDispose {
            view.keepScreenOn = false
            // The core runs on without the screen's coroutine, so it is told to stop.
            progress.stop = true
            prompt.cancel()
            finder?.stop()
        }
    }
    var step by remember { mutableStateOf<AllStep>(AllStep.Starting) }
    var pin by remember { mutableStateOf("") }
    var attempt by remember { mutableIntStateOf(0) }
    var confirming by remember { mutableStateOf<Confirming?>(null) }

    LaunchedEffect(attempt) {
        val ring = finder?.let { KeyRing(it, prompt, keys.keys, reason = "Remove the protection of your folders") }
        if (ring == null) {
            onStopped("This needs the app in front.")
            return@LaunchedEffect
        }
        try {
            val folders = keyFolders(client)
            folders.forEachIndexed { index, listed ->
                // Gone meanwhile, such as unprotected on another device.
                val folder = client.protectionOf(listed.id) ?: return@forEachIndexed
                // Unlocked all at once; a folder that locked while others took long opens again.
                if (!folder.unlocked) {
                    step = AllStep.Opening
                    withOpener(ring, keys.keys) { client.unlockAllWithKeys(it, ring) }
                    prompt.reset()
                }
                step = AllStep.Converting(index + 1, folders.size)
                if (folder.stage == ProtectionStage.PROTECTING) client.finishProtecting(folder.id, progress)
                if (folder.stage != ProtectionStage.UNPROTECTING) client.startUnprotecting(folder.id)
                client.finishUnprotecting(folder.id, progress)
            }
            step = AllStep.Removing
            // A phone opens nothing without a security key or the recovery key: phones go first.
            for ((id, _, _, credentialId) in keys.keys.filter { it.onPhone && it.id != key.id }) {
                client.removeEncryptionKey(id)
                PhoneKeys.delete(credentialId)
            }
            client.removeEncryptionKey(key.id)
            if (key.onPhone) PhoneKeys.delete(key.credentialId)
            onDone()
        } catch (e: CoreException.ReauthenticationRequired) {
            // What is done stays: the next attempt only does what is left.
            confirming = Confirming(e.detail, e.methods) { attempt += 1 }
        } catch (_: CoreException.Unauthorized) {
            onSessionEnded()
        } catch (_: CoreException.Cancelled) {
            onStopped(null)
        } catch (_: KeyFailure.Cancelled) {
            onStopped(null)
        } catch (e: KeyFailure.Failed) {
            onStopped(e.detail)
        } catch (e: CoreException) {
            onStopped(e.sentence())
        } finally {
            prompt.reset()
            pin = ""
        }
    }

    AlertDialog(
        onDismissRequest = {},
        properties = DialogProperties(dismissOnClickOutside = false, dismissOnBackPress = false),
        title = { Text("Removing folder protection") },
        text = {
            Column(
                verticalArrangement = Arrangement.spacedBy(12.dp),
                modifier = Modifier.verticalScroll(rememberScrollState()),
            ) {
                when (val now = step) {
                    AllStep.Starting -> LinearProgressIndicator(Modifier.fillMaxWidth())
                    AllStep.Opening -> KeySteps(prompt, pin, onPin = { pin = it })
                    is AllStep.Converting -> {
                        Text("Folder ${now.index} of ${now.total}: decrypting its files on this phone and uploading them in plain.")
                        // Each file counts twice: down, then up.
                        val total = progress.bytes * 2
                        if (total > 0) {
                            LinearProgressIndicator(
                                progress = { (progress.moved.toFloat() / total).coerceIn(0f, 1f) },
                                modifier = Modifier.fillMaxWidth(),
                            )
                        } else {
                            LinearProgressIndicator(Modifier.fillMaxWidth())
                        }
                        progress.line?.let { Text(it, style = MaterialTheme.typography.bodySmall) }
                    }
                    AllStep.Removing -> {
                        Text("Removing “${key.name}”…")
                        LinearProgressIndicator(Modifier.fillMaxWidth())
                    }
                }
                Text(
                    KEEP_OPEN_UNPROTECTING,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        },
        confirmButton = {
            if (step == AllStep.Opening && prompt.pinOf != null) {
                TextButton(
                    enabled = pin.isNotEmpty(),
                    onClick = {
                        prompt.submitPin(pin)
                        pin = ""
                    },
                ) { Text("Continue") }
            }
        },
        dismissButton = {
            TextButton(onClick = {
                progress.stop = true
                prompt.cancel()
                onStopped(null)
            }) { Text("Stop") }
        },
    )
    confirming?.let { asked ->
        ConfirmItsYouDialog(
            client = client,
            confirming = asked,
            onConfirmed = {
                confirming = null
                asked.retry()
            },
            onOpenWeb = { openLink(context, client.webSettingsUrl()) },
            onDismiss = {
                confirming = null
                onStopped(null)
            },
        )
    }
}
