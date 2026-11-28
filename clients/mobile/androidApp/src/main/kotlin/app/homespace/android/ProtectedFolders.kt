package app.homespace.android

import android.content.Context
import android.net.Uri
import android.os.Handler
import android.os.Looper
import android.provider.OpenableColumns
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.DialogProperties
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.homespace_core.BinnedFile
import uniffi.homespace_core.ConversionListener
import uniffi.homespace_core.ConversionStep
import uniffi.homespace_core.Converted
import uniffi.homespace_core.CoreClient
import uniffi.homespace_core.CoreException
import uniffi.homespace_core.EncryptionKeys
import uniffi.homespace_core.KeyFailure
import uniffi.homespace_core.LockKind
import uniffi.homespace_core.PickedUpload
import uniffi.homespace_core.PreparedProtection
import uniffi.homespace_core.ProtectedInfo
import uniffi.homespace_core.ProtectionStage
import uniffi.homespace_core.VaultOpener
import uniffi.homespace_core.folderPasswordProblem

// The texts are the desktop's (`clients/desktop/src/browser/protect`), said of this phone.
private const val ABOUT_KEYS = "End-to-end encryption: the files in this folder and their names are " +
    "encrypted on this phone before they are uploaded. Only you can open them again, with one of " +
    "your encryption keys and its PIN; the server cannot read them."
private const val ABOUT_PASSWORD = "Its files and names are encrypted on this phone before they are " +
    "uploaded. The server never sees the password."
private const val PREVIOUS_VERSIONS = "The previous versions of the files in this folder will be " +
    "deleted. Deleting something inside a protected folder deletes it for good."
private const val ONE_KEY = "You have only one encryption key registered. If you lose it, you lose " +
    "access to the files in this folder. You can register more keys in Settings › Account."
private const val NO_KEY = "You have no encryption key registered yet. Register one in Settings › " +
    "Account, then protect the folder with it."
private const val PASSWORD_NOTE = "Without the password and the recovery key you get next, nobody " +
    "can open the files, not even the server's administrator."
private const val FOLDER_KEY_FILE = "home-space-folder-recovery-key.txt"
private const val KEEP_OPEN = "Keep the app open until it is done. If it stops, Finish protecting " +
    "goes on where it stopped."
internal const val KEEP_OPEN_UNPROTECTING = "Keep the app open until it is done. If it stops, " +
    "Finish unprotecting goes on where it stopped."
private const val SHOWN_BINNED = 10
private const val KEEP_OPEN_UPLOADING = "Keep the app open until it is done: the files are " +
    "encrypted with the folder's keys, which are on this phone only while it is unlocked."

/** The folder on screen, or one of its rows, as far as protection goes. */
internal data class Protection(
    /** The protected folder it is in or is; `null` outside every one. */
    val folder: ProtectedInfo?,
    /** The ids of every protected folder, for their rows' locks. */
    val roots: Map<String, ProtectedInfo>,
) {
    val inside: Boolean get() = folder != null
    val locked: Boolean get() = folder?.unlocked == false
    /** Being unprotected: nothing may change in it until that is done. */
    val frozen: Boolean get() = folder?.stage == ProtectionStage.UNPROTECTING

    companion object {
        val NONE = Protection(null, emptyMap())
    }
}

/** What stands in for the listing of a locked protected folder. */
@Composable
internal fun LockedFolder(name: String, onUnlock: () -> Unit, modifier: Modifier = Modifier) {
    Column(
        modifier = modifier.fillMaxSize().padding(32.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp, Alignment.CenterVertically),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Icon(
            painterResource(R.drawable.ic_lock),
            contentDescription = null,
            tint = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.size(48.dp),
        )
        Text("“${name}” is protected", style = MaterialTheme.typography.titleMedium, textAlign = TextAlign.Center)
        Text(
            "Unlock it to see its files. They are encrypted end to end.",
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            textAlign = TextAlign.Center,
        )
        Button(onClick = onUnlock) { Text("Unlock") }
    }
}

/** Where a protect or unlock dialog is. */
private sealed interface Stage {
    data object Form : Stage
    data object Working : Stage
    /** A password folder's recovery key, shown once before the folder is converted. */
    data class Shown(val recoveryKey: String, val info: ProtectedInfo) : Stage
}

/**
 * Protects the folder [id], named [name], with [lock]: one of the user's encryption keys, or a
 * password. Ends with [onProtected] once the server has the protection; its content is converted
 * after that.
 */
@Composable
internal fun ProtectDialog(
    client: CoreClient,
    id: String,
    name: String,
    lock: LockKind,
    onProtected: (ProtectedInfo) -> Unit,
    onGoToAccount: () -> Unit,
    onDismiss: () -> Unit,
    onSessionEnded: () -> Unit,
    tell: (String) -> Unit,
) {
    val keyed = lock == LockKind.SECURITY_KEY
    val context = LocalContext.current
    val activity = remember(context) { context.activity() }
    val finder = remember(activity, keyed) { if (keyed) activity?.let(::KeyFinder) else null }
    val prompt = remember { KeyPrompt() }
    DisposableEffect(finder) {
        finder?.start()
        onDispose {
            prompt.cancel()
            finder?.stop()
        }
    }
    val scope = rememberCoroutineScope()
    var stage by remember { mutableStateOf<Stage>(Stage.Form) }
    var keys by remember { mutableStateOf<EncryptionKeys?>(null) }
    var password by remember { mutableStateOf("") }
    var repeat by remember { mutableStateOf("") }
    var pin by remember { mutableStateOf("") }
    var error by remember { mutableStateOf<String?>(null) }
    var confirming by remember { mutableStateOf<Confirming?>(null) }
    var job by remember { mutableStateOf<Job?>(null) }
    LaunchedEffect(keyed) {
        if (keyed) {
            keys = try {
                client.encryptionKeys()
            } catch (_: CoreException.Unauthorized) {
                onSessionEnded()
                null
            } catch (e: CoreException) {
                error = e.sentence()
                null
            }
        }
    }

    fun send(prepared: PreparedProtection) {
        scope.launch {
            try {
                val info = client.sendProtection(prepared)
                val shown = prepared.recoveryKey()
                if (shown != null) stage = Stage.Shown(shown, info) else onProtected(info)
            } catch (e: CoreException.ReauthenticationRequired) {
                confirming = Confirming(e.detail, e.methods) { send(prepared) }
            } catch (_: CoreException.Unauthorized) {
                onSessionEnded()
            } catch (e: CoreException) {
                error = e.sentence()
                stage = Stage.Form
            }
        }
    }

    val start = start@{
        error = null
        val prepared: suspend () -> PreparedProtection
        if (keyed) {
            val registered = keys?.keys ?: return@start
            val ring = finder?.let { KeyRing(it, prompt, registered, reason = "Protect “$name”") } ?: return@start
            prepared = {
                withOpener(ring, registered) { opener -> client.prepareKeyProtection(id, opener, ring) }
            }
        } else {
            folderPasswordProblem(password, repeat)?.let {
                error = it
                return@start
            }
            prepared = { client.preparePasswordProtection(id, password) }
        }
        stage = Stage.Working
        job = scope.launch {
            try {
                val made = prepared()
                prompt.tell("Saving…")
                send(made)
            } catch (_: KeyFailure.Cancelled) {
                stage = Stage.Form
            } catch (_: CoreException.Cancelled) {
                stage = Stage.Form
            } catch (e: KeyFailure.Failed) {
                error = e.detail
                stage = Stage.Form
            } catch (_: CoreException.Unauthorized) {
                onSessionEnded()
            } catch (e: CoreException) {
                error = e.sentence()
                stage = Stage.Form
            } finally {
                prompt.reset()
                pin = ""
            }
        }
        prompt.attach(job)
    }

    when (val now = stage) {
        is Stage.Shown -> SecretDialog(
            title = "Save the recovery key",
            note = "If you forget the password, this key is the only way to open “${name}”. Keep it " +
                "somewhere safe, away from this phone. It is shown only now.",
            secret = now.recoveryKey,
            fileName = FOLDER_KEY_FILE,
            fileText = "Home Space recovery key of the folder “${name}”\n\n${now.recoveryKey}\n",
            done = "I saved it",
            tell = tell,
            onDone = { onProtected(now.info) },
        )
        else -> AlertDialog(
            onDismissRequest = {},
            properties = KeepOpen,
            title = { Text(if (keyed) "Protect “${name}”" else "Protect “${name}” with a password") },
            text = {
                Column(
                    verticalArrangement = Arrangement.spacedBy(12.dp),
                    modifier = Modifier.verticalScroll(rememberScrollState()),
                ) {
                    val registered = keys?.keys
                    when {
                        now == Stage.Working && keyed -> KeySteps(prompt, pin, onPin = { pin = it })
                        now == Stage.Working -> {
                            Text("Protecting…")
                            LinearProgressIndicator(Modifier.fillMaxWidth())
                        }
                        keyed && keys == null && error == null -> {
                            Text("Loading your encryption keys…")
                            LinearProgressIndicator(Modifier.fillMaxWidth())
                        }
                        keyed && registered.isNullOrEmpty() -> {
                            Text(ABOUT_KEYS)
                            if (keys != null) Text(NO_KEY, color = MaterialTheme.colorScheme.error)
                        }
                        keyed -> {
                            Text(ABOUT_KEYS)
                            Text(PREVIOUS_VERSIONS)
                            if (registered?.size == 1 && keys?.recoveryKeyAddedAt == null) {
                                Text(ONE_KEY, color = MaterialTheme.colorScheme.error)
                            }
                            Text(
                                when {
                                    registered?.thisPhone() != null -> "Then confirm with your fingerprint or face."
                                    finder?.nfc == true ->
                                        "Then plug in one of your keys or hold it to the back of the phone, " +
                                            "enter its PIN and touch it."
                                    else -> "Then plug in one of your keys, enter its PIN and touch it."
                                },
                            )
                            if (finder == null) {
                                Text("Security keys need the app in front.", color = MaterialTheme.colorScheme.error)
                            }
                        }
                        else -> {
                            Text(ABOUT_PASSWORD)
                            PasswordField("Password", password) { password = it }
                            PasswordField("Repeat the password", repeat) { repeat = it }
                            Text(PREVIOUS_VERSIONS)
                            Text(
                                PASSWORD_NOTE,
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                    }
                    error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
                }
            },
            confirmButton = {
                when {
                    now == Stage.Working -> if (prompt.pinOf != null) {
                        TextButton(
                            enabled = pin.isNotEmpty(),
                            onClick = {
                                prompt.submitPin(pin)
                                pin = ""
                            },
                        ) { Text("Continue") }
                    }
                    keyed && keys != null && keys?.keys.isNullOrEmpty() ->
                        TextButton(onClick = onGoToAccount) { Text("Go to Account") }
                    else -> TextButton(
                        enabled = if (keyed) finder != null && !keys?.keys.isNullOrEmpty() else password.isNotEmpty(),
                        onClick = start,
                    ) { Text("Protect") }
                }
            },
            dismissButton = {
                TextButton(onClick = {
                    if (now == Stage.Working) {
                        prompt.cancel()
                        job?.cancel()
                    } else {
                        onDismiss()
                    }
                }) { Text("Cancel") }
            },
        )
    }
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
                stage = Stage.Form
            },
        )
    }
}

/**
 * Unlocks the protected folder [info], named [name]: with its password, or one of the user's
 * encryption keys, which it looks for at once; either way, a recovery key does instead.
 */
@Composable
internal fun UnlockDialog(
    client: CoreClient,
    info: ProtectedInfo,
    name: String,
    onUnlocked: () -> Unit,
    onDismiss: () -> Unit,
    onSessionEnded: () -> Unit,
    /** A forgotten password is replaced, with the folder's recovery key, as on the desktop. */
    onForgotPassword: (() -> Unit)? = null,
) {
    val keyed = info.lock == LockKind.SECURITY_KEY
    val context = LocalContext.current
    val activity = remember(context) { context.activity() }
    val finder = remember(activity, keyed) { if (keyed) activity?.let(::KeyFinder) else null }
    val prompt = remember { KeyPrompt() }
    DisposableEffect(finder) {
        finder?.start()
        onDispose {
            prompt.cancel()
            finder?.stop()
        }
    }
    val scope = rememberCoroutineScope()
    var working by remember { mutableStateOf(false) }
    var byRecovery by remember { mutableStateOf(false) }
    var secret by remember { mutableStateOf("") }
    var pin by remember { mutableStateOf("") }
    var error by remember { mutableStateOf<String?>(null) }
    var keys by remember { mutableStateOf<EncryptionKeys?>(null) }
    var job by remember { mutableStateOf<Job?>(null) }

    fun unlock(action: suspend () -> Unit) {
        error = null
        working = true
        job = scope.launch {
            try {
                action()
                onUnlocked()
            } catch (_: KeyFailure.Cancelled) {
                byRecovery = byRecovery || !keyed
            } catch (_: CoreException.Cancelled) {
            } catch (e: KeyFailure.Failed) {
                error = e.detail
            } catch (_: CoreException.Unauthorized) {
                onSessionEnded()
            } catch (e: CoreException) {
                error = e.sentence()
            } finally {
                working = false
                prompt.reset()
                pin = ""
            }
        }
        prompt.attach(job)
    }

    // This phone's key first, with a fingerprint or face check; a security key after.
    fun withKey() {
        val registered = keys?.keys.orEmpty()
        val ring = finder?.let { KeyRing(it, prompt, registered, reason = "Unlock “$name”") } ?: return
        if (registered.isEmpty()) return
        unlock {
            withOpener(ring, registered) { opener -> client.unlockWithKeys(info.id, opener, ring) }
        }
    }

    // A security-key folder looks for one of the user's keys at once.
    LaunchedEffect(keyed) {
        if (!keyed) return@LaunchedEffect
        keys = try {
            client.encryptionKeys()
        } catch (_: CoreException.Unauthorized) {
            onSessionEnded()
            return@LaunchedEffect
        } catch (e: CoreException) {
            error = e.sentence()
            return@LaunchedEffect
        }
        if (keys?.keys.isNullOrEmpty()) byRecovery = true else withKey()
    }

    val submit = {
        val typed = secret
        when {
            keyed && byRecovery -> {
                val ring = finder?.let { KeyRing(it, prompt, keys?.keys.orEmpty()) }
                if (ring != null) unlock { client.unlockWithKeys(info.id, VaultOpener.RecoveryKey(typed), ring) }
            }
            keyed -> withKey()
            byRecovery -> unlock { client.unlockWithFolderRecoveryKey(info.id, typed) }
            else -> unlock { client.unlockWithPassword(info.id, typed) }
        }
    }

    AlertDialog(
        onDismissRequest = {},
        properties = KeepOpen,
        title = { Text("Unlock “${name}”") },
        text = {
            Column(
                verticalArrangement = Arrangement.spacedBy(12.dp),
                modifier = Modifier.verticalScroll(rememberScrollState()),
            ) {
                when {
                    working && keyed && !byRecovery -> KeySteps(prompt, pin, onPin = { pin = it })
                    working -> {
                        Text("Unlocking…")
                        LinearProgressIndicator(Modifier.fillMaxWidth())
                    }
                    byRecovery -> {
                        Text(
                            if (keyed) {
                                "Type the recovery key of your encryption keys. It opens every folder you " +
                                    "protected with them."
                            } else {
                                "Type the folder's recovery key, which you saved when you protected it."
                            },
                        )
                        OutlinedTextField(
                            value = secret,
                            onValueChange = { secret = it },
                            label = { Text("Recovery key") },
                            singleLine = true,
                            visualTransformation = PasswordVisualTransformation(),
                            modifier = Modifier.fillMaxWidth(),
                        )
                        if (!keyed || !keys?.keys.isNullOrEmpty()) {
                            TextButton(onClick = {
                                byRecovery = false
                                secret = ""
                                if (keyed) withKey()
                            }) { Text(if (keyed) "Use a security key" else "Use the password") }
                        }
                    }
                    keyed -> {
                        Text(
                            when {
                                keys?.keys?.onSecurityKeys().isNullOrEmpty() ->
                                    "Confirm with your fingerprint or face."
                                finder?.nfc == true ->
                                    "Plug in one of your encryption keys or hold it to the back of the phone."
                                else -> "Plug in one of your encryption keys."
                            },
                        )
                        TextButton(onClick = {
                            byRecovery = true
                            error = null
                        }) { Text("Lost your security key?") }
                    }
                    else -> {
                        PasswordField("Password", secret) { secret = it }
                        TextButton(onClick = {
                            if (onForgotPassword != null) {
                                onForgotPassword()
                            } else {
                                byRecovery = true
                                secret = ""
                                error = null
                            }
                        }) { Text("Forgot the password?") }
                    }
                }
                error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
            }
        },
        confirmButton = {
            when {
                working && prompt.pinOf != null -> TextButton(
                    enabled = pin.isNotEmpty(),
                    onClick = {
                        prompt.submitPin(pin)
                        pin = ""
                    },
                ) { Text("Continue") }
                working -> {}
                keyed && !byRecovery -> TextButton(
                    enabled = finder != null && !keys?.keys.isNullOrEmpty(),
                    onClick = { withKey() },
                ) { Text("Try again") }
                else -> TextButton(enabled = secret.isNotEmpty(), onClick = submit) { Text("Unlock") }
            }
        },
        dismissButton = {
            TextButton(onClick = {
                if (working) {
                    prompt.cancel()
                    job?.cancel()
                } else {
                    onDismiss()
                }
            }) { Text("Cancel") }
        },
    )
}

/** How a conversion goes, as [ConversionListener] tells it, kept on the main thread. */
internal class ConversionProgress(private val decrypting: Boolean) : ConversionListener {
    private val main = Handler(Looper.getMainLooper())
    var files by mutableStateOf(0u)
    var bytes by mutableLongStateOf(0L)
    var moved by mutableLongStateOf(0L)
    var line by mutableStateOf<String?>(null)

    override fun planned(files: UInt, bytes: ULong) {
        main.post {
            this.files = files
            this.bytes = bytes.toLong()
        }
    }

    override fun file(name: String, index: UInt, step: ConversionStep) {
        val doing = when (step) {
            ConversionStep.DOWNLOADING -> "Downloading"
            ConversionStep.CONVERTING -> if (decrypting) "Decrypting" else "Encrypting"
            ConversionStep.UPLOADING -> "Uploading"
        }
        main.post { line = "${doing} “${name}”, file ${index} of ${files}" }
    }

    override fun moved(bytes: ULong) {
        main.post { moved = bytes.toLong() }
    }

    /** Set by Stop: the core ends the work before its next file or chunk. */
    @Volatile
    var stop = false

    override fun stopped(): Boolean = stop
}

/**
 * Replaces the content of the unlocked folder [id], named [name], with its encrypted form, or
 * with its plain form when [unprotect], with the progress on screen. The screen stays on
 * meanwhile. A change the server wants confirmed asks first, then goes on.
 */
@Composable
internal fun ConversionDialog(
    client: CoreClient,
    id: String,
    name: String,
    unprotect: Boolean,
    onFinished: (Converted) -> Unit,
    onStopped: (String?) -> Unit,
    onSessionEnded: () -> Unit,
) {
    val context = LocalContext.current
    val progress = remember { ConversionProgress(decrypting = unprotect) }
    val view = LocalView.current
    DisposableEffect(view) {
        view.keepScreenOn = true
        onDispose {
            view.keepScreenOn = false
            // The core runs on without the screen's coroutine, so it is told to stop.
            progress.stop = true
        }
    }
    val scope = rememberCoroutineScope()
    var job by remember { mutableStateOf<Job?>(null) }
    var attempt by remember { mutableStateOf(0) }
    var confirming by remember { mutableStateOf<Confirming?>(null) }
    LaunchedEffect(id, attempt) {
        job = scope.launch {
            try {
                onFinished(if (unprotect) client.finishUnprotecting(id, progress) else client.finishProtecting(id, progress))
            } catch (e: CoreException.ReauthenticationRequired) {
                // What is done stays: the next attempt only does what is left.
                confirming = Confirming(e.detail, e.methods) { attempt += 1 }
            } catch (_: CoreException.Unauthorized) {
                onSessionEnded()
            } catch (_: CoreException.Cancelled) {
                onStopped(null)
            } catch (e: CoreException) {
                onStopped(e.sentence())
            }
        }
    }
    AlertDialog(
        onDismissRequest = {},
        properties = DialogProperties(dismissOnClickOutside = false, dismissOnBackPress = false),
        title = { Text(if (unprotect) "Unprotecting “${name}”" else "Protecting “${name}”") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Text(
                    if (unprotect) {
                        "Decrypting its files on this phone and uploading them in plain."
                    } else {
                        "Encrypting its files on this phone and uploading them."
                    },
                )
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
                Text(
                    if (unprotect) KEEP_OPEN_UNPROTECTING else KEEP_OPEN,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        },
        confirmButton = {},
        dismissButton = {
            TextButton(onClick = {
                progress.stop = true
                job?.cancel()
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

/**
 * Asks before unprotecting the unlocked folder [info], named [name], then starts it: its files
 * are decrypted after that ([onStarted]). The server may want the user to confirm it is them.
 */
@Composable
internal fun UnprotectDialog(
    client: CoreClient,
    info: ProtectedInfo,
    name: String,
    onStarted: () -> Unit,
    onDismiss: () -> Unit,
    onSessionEnded: () -> Unit,
) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    var confirming by remember { mutableStateOf<Confirming?>(null) }

    fun start() {
        busy = true
        error = null
        scope.launch {
            try {
                client.startUnprotecting(info.id)
                onStarted()
            } catch (e: CoreException.ReauthenticationRequired) {
                confirming = Confirming(e.detail, e.methods) { start() }
            } catch (_: CoreException.Unauthorized) {
                onSessionEnded()
            } catch (e: CoreException) {
                error = e.sentence()
            } finally {
                busy = false
            }
        }
    }

    AlertDialog(
        onDismissRequest = {},
        properties = KeepOpen,
        title = { Text("Unprotect “${name}”?") },
        text = {
            Column(
                verticalArrangement = Arrangement.spacedBy(12.dp),
                modifier = Modifier.verticalScroll(rememberScrollState()),
            ) {
                Text(
                    "Its files and names are decrypted on this phone and stored on the server in plain " +
                        "again, where the server can read them.",
                )
                Text("The previous versions of the files in this folder will be deleted.")
                Text(
                    KEEP_OPEN_UNPROTECTING,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
            }
        },
        confirmButton = {
            TextButton(enabled = !busy, onClick = ::start) {
                Text(if (busy) "Working…" else "Unprotect", color = MaterialTheme.colorScheme.error)
            }
        },
        dismissButton = { TextButton(enabled = !busy, onClick = onDismiss) { Text("Cancel") } },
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
            onDismiss = { confirming = null },
        )
    }
}

/** Offers to delete for good [items], the files of the newly protected [name] still plain in the bin. */
@Composable
internal fun BinnedDialog(
    client: CoreClient,
    name: String,
    items: List<BinnedFile>,
    onDone: (String?) -> Unit,
) {
    val scope = rememberCoroutineScope()
    var busy by remember { mutableStateOf(false) }
    val count = if (items.size == 1) "1 file" else "${items.size} files"
    AlertDialog(
        onDismissRequest = { onDone(null) },
        properties = KeepOpen,
        title = { Text("Delete ${count} of “${name}” from the recycle bin?") },
        text = {
            Column(
                verticalArrangement = Arrangement.spacedBy(8.dp),
                modifier = Modifier.verticalScroll(rememberScrollState()),
            ) {
                Text(
                    "They were deleted from the folder before it was protected, so they are still in " +
                        "the bin unencrypted. Deleting them for good cannot be undone.",
                )
                items.take(SHOWN_BINNED).forEach {
                    Text(it.path, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
                if (items.size > SHOWN_BINNED) {
                    Text("and ${items.size - SHOWN_BINNED} more", style = MaterialTheme.typography.bodySmall)
                }
            }
        },
        confirmButton = {
            TextButton(
                enabled = !busy,
                onClick = {
                    busy = true
                    scope.launch {
                        val failed = try {
                            client.deleteForever(items.map { it.id })
                            null
                        } catch (e: CoreException) {
                            e.sentence()
                        }
                        onDone(failed ?: "Deleted for good.")
                    }
                },
            ) { Text(if (busy) "Deleting…" else "Delete for good", color = MaterialTheme.colorScheme.error) }
        },
        dismissButton = { TextButton(onClick = { onDone(null) }) { Text("Keep them") } },
    )
}

/**
 * Encrypts the picked [files] on this phone and uploads them into [folder], inside an unlocked
 * protected folder, with the progress on screen. Unlike other uploads they go now and not in the
 * background: the keys that encrypt them are in memory only while the folder is unlocked.
 * [onDone] gets what to tell the user.
 */
@Composable
internal fun ProtectedUploadDialog(
    client: CoreClient,
    folder: Crumb,
    files: List<Uri>,
    onDone: (String) -> Unit,
    onSessionEnded: () -> Unit,
) {
    val context = LocalContext.current
    val progress = remember { ConversionProgress(decrypting = false) }
    var stopping by remember { mutableStateOf(false) }
    val view = LocalView.current
    DisposableEffect(view) {
        view.keepScreenOn = true
        onDispose {
            view.keepScreenOn = false
            progress.stop = true
        }
    }
    LaunchedEffect(files) {
        val parent = folder.id ?: return@LaunchedEffect onDone(NOT_INSIDE_PROTECTED)
        val picked = withContext(Dispatchers.IO) { files.map { pickedUpload(context, it) } }
        try {
            val sent = client.uploadProtected(parent, picked, AndroidPickedFiles(context), progress)
            onDone(
                if (sent == 1u) "“${picked[0].name}” is uploaded, encrypted." else "$sent files are uploaded, encrypted.",
            )
        } catch (_: CoreException.Cancelled) {
            onDone("Stopped. The files uploaded before it are in the folder.")
        } catch (_: CoreException.Unauthorized) {
            onSessionEnded()
        } catch (e: CoreException) {
            onDone(e.sentence())
        }
    }
    AlertDialog(
        onDismissRequest = {},
        properties = DialogProperties(dismissOnClickOutside = false, dismissOnBackPress = false),
        title = { Text("Uploading to “${folder.name}”") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Text("Encrypting the files on this phone and uploading them.")
                // Each file counts twice: copied here, then uploaded.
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
                Text(
                    KEEP_OPEN_UPLOADING,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        },
        confirmButton = {},
        dismissButton = {
            // The file on its way finishes first.
            TextButton(enabled = !stopping, onClick = {
                stopping = true
                progress.stop = true
            }) { Text(if (stopping) "Stopping…" else "Stop") }
        },
    )
}

private const val NOT_INSIDE_PROTECTED = "Files go encrypted only into a protected folder."

/** The name and size of the picked file [uri], for the upload and its progress. */
private fun pickedUpload(context: Context, uri: Uri): PickedUpload {
    var name: String? = null
    var size = 0L
    try {
        context.contentResolver.query(
            uri,
            arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE),
            null,
            null,
            null,
        )?.use {
            if (it.moveToFirst()) {
                name = it.getString(0)
                if (!it.isNull(1)) size = it.getLong(1)
            }
        }
    } catch (_: RuntimeException) {
        // Some providers can't say; the name then comes from the address.
    }
    val shown = name?.takeIf { it.isNotBlank() } ?: uri.lastPathSegment?.substringAfterLast('/') ?: "file"
    return PickedUpload(shown, uri.toString(), size.coerceAtLeast(0).toULong())
}

/**
 * Gives the password folder [info], named [name], a new password, proven with its current one
 * or, [recovering], with its recovery key, which is then replaced by a new one shown once. The
 * folder is unlocked afterwards ([onChanged]). The server may want the user to confirm it is them.
 */
@Composable
internal fun ChangePasswordDialog(
    client: CoreClient,
    info: ProtectedInfo,
    name: String,
    recovering: Boolean,
    onChanged: () -> Unit,
    onDismiss: () -> Unit,
    onSessionEnded: () -> Unit,
    tell: (String) -> Unit,
) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var current by remember { mutableStateOf("") }
    var password by remember { mutableStateOf("") }
    var repeat by remember { mutableStateOf("") }
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    var confirming by remember { mutableStateOf<Confirming?>(null) }
    var newKey by remember { mutableStateOf<String?>(null) }

    fun change() {
        folderPasswordProblem(password, repeat)?.let {
            error = it
            return
        }
        busy = true
        error = null
        scope.launch {
            try {
                val key = client.changeFolderPassword(info.id, current, recovering, password)
                if (key != null) {
                    newKey = key
                } else {
                    tell("The password of “${name}” is changed.")
                    onChanged()
                }
            } catch (e: CoreException.ReauthenticationRequired) {
                confirming = Confirming(e.detail, e.methods) { change() }
            } catch (_: CoreException.Unauthorized) {
                onSessionEnded()
            } catch (e: CoreException) {
                error = e.sentence()
            } finally {
                busy = false
            }
        }
    }

    newKey?.let { key ->
        SecretDialog(
            title = "Save the recovery key",
            note = "If you forget the password, this key is the only way to open “${name}”. Keep it " +
                "somewhere safe, away from this phone. It is shown only now, and the one from before " +
                "no longer works.",
            secret = key,
            fileName = FOLDER_KEY_FILE,
            fileText = "Home Space recovery key of the folder “${name}”\n\n${key}\n",
            done = "I saved it",
            tell = tell,
            onDone = onChanged,
        )
        return
    }

    AlertDialog(
        onDismissRequest = {},
        properties = KeepOpen,
        title = { Text(if (recovering) "Set a new password for “${name}”" else "Change the password of “${name}”") },
        text = {
            Column(
                verticalArrangement = Arrangement.spacedBy(12.dp),
                modifier = Modifier.verticalScroll(rememberScrollState()),
            ) {
                if (recovering) {
                    Text(
                        "Type the folder's recovery key, then choose a new password. You get a new " +
                            "recovery key, and the old one stops working.",
                    )
                }
                PasswordField(if (recovering) "Recovery key" else "Current password", current) { current = it }
                PasswordField("New password", password) { password = it }
                PasswordField("Repeat the new password", repeat) { repeat = it }
                if (busy) LinearProgressIndicator(Modifier.fillMaxWidth())
                error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
            }
        },
        confirmButton = {
            TextButton(
                enabled = !busy && current.isNotEmpty() && password.isNotEmpty(),
                onClick = ::change,
            ) { Text(if (recovering) "Set password" else "Change password") }
        },
        dismissButton = { TextButton(enabled = !busy, onClick = onDismiss) { Text("Cancel") } },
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
            onDismiss = { confirming = null },
        )
    }
}

/**
 * How far the decrypted copy of a file for a player has come, as [ConversionListener] tells it,
 * kept on the main thread: [fraction] of the download, null while it decrypts.
 */
internal class DecryptProgress : ConversionListener {
    private val main = Handler(Looper.getMainLooper())
    private var total = 0L

    /** Whether a copy is being made: the file is in a protected folder. */
    var active by mutableStateOf(false)
        private set
    var fraction by mutableStateOf<Float?>(0f)
        private set

    override fun planned(files: UInt, bytes: ULong) {
        main.post {
            total = bytes.toLong()
            active = true
        }
    }

    override fun file(name: String, index: UInt, step: ConversionStep) {
        if (step == ConversionStep.CONVERTING) main.post { fraction = null }
    }

    override fun moved(bytes: ULong) {
        main.post { if (total > 0) fraction = (bytes.toFloat() / total).coerceIn(0f, 1f) }
    }

    /** Set when the player goes: the core ends the download at its next chunk. */
    @Volatile
    var stop = false

    override fun stopped(): Boolean = stop
}
