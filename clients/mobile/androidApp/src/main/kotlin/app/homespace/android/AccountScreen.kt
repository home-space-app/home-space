package app.homespace.android

import android.app.Activity
import android.content.ClipData
import android.content.ClipDescription
import android.content.ClipboardManager
import android.content.Context
import android.content.ContextWrapper
import android.os.Build
import android.os.PersistableBundle
import android.text.format.DateUtils
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.ListItem
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.DialogProperties
import java.time.Instant
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.homespace_core.Account
import uniffi.homespace_core.AppEnrolment
import uniffi.homespace_core.ConfirmMethod
import uniffi.homespace_core.CoreClient
import uniffi.homespace_core.CoreException
import uniffi.homespace_core.EncryptionKey
import uniffi.homespace_core.EncryptionKeys
import uniffi.homespace_core.KeyFailure
import uniffi.homespace_core.PreparedUnlocker
import uniffi.homespace_core.QrMatrix
import uniffi.homespace_core.SignInKey
import uniffi.homespace_core.VaultOpener

private val QR_SIZE = 200.dp
/** The light border around a QR code that scanners need, in modules. */
private const val QR_QUIET_MODULES = 4
private val SECRET_CORNER = 8.dp
private const val CODES_FILE = "home-space-recovery-codes.txt"
private const val RECOVERY_KEY_FILE = "home-space-recovery-key.txt"

private const val ENCRYPTION_INTRO =
    "Security keys that encrypt your protected folders and open them again, each with its PIN. " +
        "They never sign you in, even when they are on the same key as a sign-in key."
private const val CODES_NOTE =
    "Save these recovery codes somewhere safe. Each one signs you in once if you lose your " +
        "passkeys, security keys and authenticator app. They are shown only now."
private const val RECOVERY_KEY_NOTE =
    "Write it down or save it somewhere safe, away from your security keys. It opens your " +
        "protected folders if you lose them, and is shown only now."
private const val NO_PASSKEY_HERE =
    "This account confirms it is you with a passkey or the identity provider, which this app " +
        "cannot use yet. Do this in the web app instead."

/** A change the server wants the user to confirm first, and what to do once they did. */
internal class Confirming(val detail: String, val methods: List<ConfirmMethod>, val retry: () -> Unit)

/** The dialogs of the Account screen, one at a time. */
private sealed interface AccountDialog {
    data object ChangePassword : AccountDialog
    data class SetUpApp(val enrolment: AppEnrolment) : AccountDialog
    data object RemoveApp : AccountDialog
    data class Codes(val codes: List<String>) : AccountDialog
    data class RenameKey(val key: SignInKey) : AccountDialog
    data class RemoveKey(val key: SignInKey) : AccountDialog
    data class AddEncryptionKey(val keys: EncryptionKeys) : AccountDialog
    data class NewRecoveryKey(val keys: EncryptionKeys) : AccountDialog
    data class RemoveEncryptionKey(val key: EncryptionKey) : AccountDialog
}

/**
 * The account: profile, password, two-factor sign-in and the sign-in and encryption keys, as the
 * desktop's and the web's Settings → Account have them. Adding a passkey or sign-in key is the web
 * app's: Android lets apps make them only for sites that list the app.
 */
@Composable
internal fun AccountScreen(session: Session.SignedIn, model: SessionViewModel, onBack: () -> Unit) {
    val client = session.client
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val snackbar = remember { SnackbarHostState() }
    var loads by remember { mutableIntStateOf(0) }
    var failure by remember { mutableStateOf<String?>(null) }
    val reload = { loads++ }
    val account by produceState<Account?>(null, client, loads) {
        value = load(model, { failure = it }) { client.account() } ?: value
    }
    val signInKeys by produceState<List<SignInKey>?>(null, client, loads, account?.passkeys) {
        if (account?.passkeys == true && account?.external == false) {
            value = load(model, { failure = it }) { client.signInKeys() } ?: value
        }
    }
    val encryption by produceState<EncryptionKeys?>(null, client, loads, account?.encryption) {
        if (account?.encryption == true) {
            value = load(model, { failure = it }) { client.encryptionKeys() } ?: value
        }
    }
    var dialog by remember { mutableStateOf<AccountDialog?>(null) }
    var confirming by remember { mutableStateOf<Confirming?>(null) }
    val tell: (String) -> Unit = { message -> scope.launch { snackbar.showSnackbar(message) } }

    /** Runs [action]; a change the server wants confirmed asks first, then runs again. */
    fun guard(onFailed: (String) -> Unit, action: suspend () -> Unit) {
        scope.launch {
            try {
                action()
            } catch (e: CoreException.ReauthenticationRequired) {
                confirming = Confirming(e.detail, e.methods) { guard(onFailed, action) }
            } catch (_: CoreException.Unauthorized) {
                model.onSessionEnded()
            } catch (e: CoreException) {
                onFailed(e.sentence())
            }
        }
    }

    SubPageScaffold(title = "Account", onBack = onBack, snackbarHost = { SnackbarHost(snackbar) }) { padding ->
        val shown = account
        if (shown == null) {
            Box(Modifier.padding(padding).fillMaxSize(), contentAlignment = Alignment.TopCenter) {
                if (failure != null) {
                    Text(failure.orEmpty(), modifier = Modifier.padding(24.dp))
                } else {
                    LinearProgressIndicator(Modifier.fillMaxWidth())
                }
            }
            return@SubPageScaffold
        }
        LazyColumn(modifier = Modifier.padding(padding).fillMaxSize().testTag("account")) {
            item {
                ListItem(
                    leadingContent = { Avatar(shown.username, 40.dp, MaterialTheme.typography.titleMedium) },
                    headlineContent = { Text(shown.username) },
                    supportingContent = { Text(signInMethod(shown)) },
                )
            }
            if (!shown.external) {
                item { HorizontalDivider() }
                item { SectionHeader("Password") }
                item {
                    ListItem(
                        leadingContent = { LeadingIcon(R.drawable.ic_key) },
                        headlineContent = { Text("Change password") },
                        trailingContent = { Chevron() },
                        modifier = Modifier.clickable { dialog = AccountDialog.ChangePassword },
                    )
                }
            }
            if (shown.twoFactor && !shown.external) {
                item { HorizontalDivider() }
                item { SectionHeader("Two-factor sign-in") }
                item {
                    ListItem(
                        leadingContent = { LeadingIcon(R.drawable.ic_smartphone) },
                        headlineContent = { Text("Authenticator app") },
                        supportingContent = {
                            Text(
                                if (shown.authenticatorApp) {
                                    "Set up. Signing in can take a code from it."
                                } else {
                                    "Codes from an app such as Google Authenticator, Aegis or 1Password."
                                },
                            )
                        },
                        trailingContent = {
                            if (shown.authenticatorApp) {
                                TextButton(onClick = { dialog = AccountDialog.RemoveApp }) { Text("Remove") }
                            } else {
                                TextButton(onClick = {
                                    guard(tell) { dialog = AccountDialog.SetUpApp(client.startAuthenticatorApp()) }
                                }) { Text("Set up") }
                            }
                        },
                    )
                }
                if (shown.authenticatorApp || shown.signInKeys > 0u) {
                    item {
                        ListItem(
                            leadingContent = { LeadingIcon(R.drawable.ic_lock) },
                            headlineContent = { Text("Recovery codes") },
                            supportingContent = { Text(recoveryLeft(shown.recoveryCodesLeft)) },
                            trailingContent = {
                                TextButton(onClick = {
                                    guard(tell) { dialog = AccountDialog.Codes(client.newRecoveryCodes()) }
                                }) { Text("New codes") }
                            },
                        )
                    }
                }
            }
            if (shown.passkeys && !shown.external) {
                item { HorizontalDivider() }
                item { SectionHeader("Sign-in keys") }
                items(signInKeys.orEmpty(), key = { it.id }) { key ->
                    SignInKeyRow(
                        key,
                        onRename = { dialog = AccountDialog.RenameKey(key) },
                        onRemove = { dialog = AccountDialog.RemoveKey(key) },
                    )
                }
                item {
                    ListItem(
                        leadingContent = { LeadingIcon(R.drawable.ic_open_in_new) },
                        headlineContent = { Text("Add a passkey or security key") },
                        supportingContent = { Text("In the web app") },
                        modifier = Modifier.clickable { openLink(context, client.webSettingsUrl()) },
                    )
                }
            }
            if (shown.encryption) {
                item { HorizontalDivider() }
                item { SectionHeader("Encryption keys") }
                item {
                    Text(
                        ENCRYPTION_INTRO,
                        style = MaterialTheme.typography.bodyMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.padding(horizontal = 16.dp, vertical = 4.dp),
                    )
                }
                val keys = encryption
                if (keys != null) {
                    items(keys.keys, key = { it.id }) { key ->
                        ListItem(
                            leadingContent = { LeadingIcon(R.drawable.ic_key) },
                            headlineContent = { Text(key.name) },
                            supportingContent = { Text("Encryption key · added ${day(key.addedAt)}") },
                            trailingContent = {
                                IconButton(onClick = { dialog = AccountDialog.RemoveEncryptionKey(key) }) {
                                    Icon(painterResource(R.drawable.ic_delete), contentDescription = "Remove ${key.name}")
                                }
                            },
                        )
                    }
                    if (keys.keys.isEmpty()) {
                        item {
                            ListItem(headlineContent = {
                                Text("No encryption keys yet.", color = MaterialTheme.colorScheme.onSurfaceVariant)
                            })
                        }
                    }
                    item {
                        val made = keys.recoveryKeyAddedAt
                        ListItem(
                            leadingContent = { LeadingIcon(R.drawable.ic_lock) },
                            headlineContent = { Text("Recovery key") },
                            supportingContent = {
                                Text(
                                    if (made != null) {
                                        "Created ${day(made)}. It opens your protected folders if you lose your keys."
                                    } else {
                                        "Opens your protected folders if you lose your keys."
                                    },
                                )
                            },
                            trailingContent = {
                                TextButton(
                                    enabled = keys.keys.isNotEmpty() || made != null,
                                    onClick = { dialog = AccountDialog.NewRecoveryKey(keys) },
                                ) { Text(if (made != null) "Replace" else "Create") }
                            },
                        )
                    }
                    item {
                        ListItem(
                            leadingContent = { LeadingIcon(R.drawable.ic_add) },
                            headlineContent = { Text("Add an encryption key") },
                            modifier = Modifier.clickable { dialog = AccountDialog.AddEncryptionKey(keys) },
                        )
                    }
                }
            }
        }
    }

    val close = { dialog = null }
    when (val open = dialog) {
        null -> Unit
        AccountDialog.ChangePassword -> ChangePasswordDialog(
            onChange = { current, new, onFailed ->
                guard(onFailed) {
                    client.changePassword(current, new)
                    dialog = null
                    tell("Your password was changed.")
                }
            },
            onDismiss = close,
        )
        is AccountDialog.SetUpApp -> SetUpAppDialog(
            enrolment = open.enrolment,
            onTurnOn = { code, onFailed ->
                guard(onFailed) {
                    val codes = client.confirmAuthenticatorApp(code)
                    reload()
                    dialog = if (codes.isEmpty()) null else AccountDialog.Codes(codes)
                    tell("The authenticator app is set up.")
                }
            },
            onDismiss = close,
        )
        AccountDialog.RemoveApp -> ConfirmRemoval(
            title = "Remove the authenticator app?",
            text = "Signing in no longer takes a code from it.",
            onRemove = { onFailed ->
                guard(onFailed) {
                    client.removeAuthenticatorApp()
                    dialog = null
                    reload()
                }
            },
            onDismiss = close,
        )
        is AccountDialog.Codes -> SecretDialog(
            title = "Recovery codes",
            note = CODES_NOTE,
            secret = open.codes.joinToString("\n"),
            fileName = CODES_FILE,
            fileText = "Home Space recovery codes\n\n${open.codes.joinToString("\n")}\n",
            done = "I saved them",
            tell = tell,
            onDone = {
                dialog = null
                reload()
            },
        )
        is AccountDialog.RenameKey -> NameDialog(
            title = "Rename sign-in key",
            confirm = "Rename",
            initial = open.key.name,
            save = { name ->
                try {
                    client.renameSignInKey(open.key.id, name)
                } catch (e: CoreException.ReauthenticationRequired) {
                    confirming = Confirming(e.detail, e.methods) {
                        guard(tell) {
                            client.renameSignInKey(open.key.id, name)
                            reload()
                        }
                    }
                }
            },
            onDismiss = close,
            onDone = {
                dialog = null
                reload()
            },
            onSessionEnded = model::onSessionEnded,
        )
        is AccountDialog.RemoveKey -> ConfirmRemoval(
            title = "Remove “${open.key.name}”?",
            text = "You can no longer sign in with it.",
            onRemove = { onFailed ->
                guard(onFailed) {
                    client.removeSignInKey(open.key.id)
                    dialog = null
                    reload()
                }
            },
            onDismiss = close,
        )
        is AccountDialog.RemoveEncryptionKey -> ConfirmRemoval(
            title = "Remove “${open.key.name}”?",
            text = "Your protected folders no longer open with it. Your other encryption keys and " +
                "the recovery key still open them.",
            onRemove = { onFailed ->
                guard(onFailed) {
                    client.removeEncryptionKey(open.key.id)
                    dialog = null
                    reload()
                    tell("“${open.key.name}” was removed.")
                }
            },
            onDismiss = close,
        )
        is AccountDialog.AddEncryptionKey -> EncryptionKeyDialog(
            client = client,
            keys = open.keys,
            adding = true,
            send = { prepared, onSent, onFailed ->
                guard(onFailed) {
                    client.sendUnlocker(prepared)
                    onSent()
                }
            },
            onDone = { name ->
                dialog = null
                reload()
                tell("“$name” was added to your encryption keys.")
            },
            onDismiss = close,
        )
        is AccountDialog.NewRecoveryKey -> EncryptionKeyDialog(
            client = client,
            keys = open.keys,
            adding = false,
            send = { prepared, onSent, onFailed ->
                guard(onFailed) {
                    client.sendUnlocker(prepared)
                    onSent()
                }
            },
            onDone = {
                dialog = null
                reload()
            },
            onDismiss = close,
            tell = tell,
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
            onDismiss = { confirming = null },
        )
    }
}

/** Runs [read]; `null` when it failed, after saying why. */
private suspend fun <T> load(model: SessionViewModel, failed: (String) -> Unit, read: suspend () -> T): T? = try {
    read()
} catch (_: CoreException.Unauthorized) {
    model.onSessionEnded()
    null
} catch (e: CoreException) {
    failed(e.sentence())
    null
}

private fun signInMethod(account: Account): String {
    val method = if (account.external) "Single sign-on" else "Local account"
    return if (account.isAdmin) "$method · Administrator" else method
}

/** How many recovery codes are left, as a sentence. */
private fun recoveryLeft(left: UInt): String = when (left) {
    0u -> "No recovery codes left. Make new ones so you can still sign in if you lose your devices."
    1u -> "1 recovery code left."
    else -> "$left recovery codes left."
}

private fun day(time: Instant): String = DateUtils.formatDateTime(
    null,
    time.toEpochMilli(),
    DateUtils.FORMAT_SHOW_DATE or DateUtils.FORMAT_SHOW_YEAR or DateUtils.FORMAT_ABBREV_MONTH,
)

/** A server message as a sentence: capitalised, with a full stop. */
internal fun CoreException.sentence(): String {
    val text = fileMessage().trim()
    if (text.isEmpty()) return text
    val capital = text.replaceFirstChar { it.uppercase() }
    return if (capital.last() in ".!?") capital else "$capital."
}

@Composable
private fun SignInKeyRow(key: SignInKey, onRename: () -> Unit, onRemove: () -> Unit) {
    var menu by remember { mutableStateOf(false) }
    val kind = if (key.passkey) "Passkey" else "Security key"
    val used = key.lastUsedAt?.let { "last used ${day(it)}" } ?: "never used"
    ListItem(
        leadingContent = { LeadingIcon(R.drawable.ic_key) },
        headlineContent = { Text(key.name) },
        supportingContent = {
            Column {
                Text("$kind · added ${day(key.addedAt)} · $used")
                if (!key.worksHere) {
                    Text("Works only on ${key.rpId}", color = MaterialTheme.colorScheme.error)
                }
            }
        },
        trailingContent = {
            Box {
                IconButton(onClick = { menu = true }) {
                    Icon(painterResource(R.drawable.ic_more_vert), contentDescription = "More for ${key.name}")
                }
                DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
                    DropdownMenuItem(text = { Text("Rename") }, onClick = {
                        menu = false
                        onRename()
                    })
                    DropdownMenuItem(text = { Text("Remove") }, onClick = {
                        menu = false
                        onRemove()
                    })
                }
            }
        },
    )
}

/** What a dialog with a secret in it passes: it does not close when tapped beside. */
internal val KeepOpen = DialogProperties(dismissOnClickOutside = false)

@Composable
private fun ChangePasswordDialog(
    onChange: (current: String, new: String, onFailed: (String) -> Unit) -> Unit,
    onDismiss: () -> Unit,
) {
    var current by remember { mutableStateOf("") }
    var new by remember { mutableStateOf("") }
    var repeat by remember { mutableStateOf("") }
    var error by remember { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(false) }
    val submit = {
        error = when {
            current.isEmpty() -> "Enter your current password."
            new.isEmpty() -> "Enter a new password."
            new != repeat -> "The new passwords do not match."
            else -> null
        }
        if (error == null) {
            busy = true
            onChange(current, new) {
                error = it
                busy = false
            }
        }
    }
    AlertDialog(
        onDismissRequest = onDismiss,
        properties = KeepOpen,
        title = { Text("Change password") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                PasswordField("Current password", current) { current = it }
                PasswordField("New password", new) { new = it }
                PasswordField("Repeat new password", repeat) { repeat = it }
                error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
            }
        },
        confirmButton = {
            TextButton(onClick = submit, enabled = !busy) { Text(if (busy) "Changing…" else "Change password") }
        },
        dismissButton = { TextButton(onClick = onDismiss) { Text("Cancel") } },
    )
}

@Composable
internal fun PasswordField(label: String, value: String, onChange: (String) -> Unit) {
    OutlinedTextField(
        value = value,
        onValueChange = onChange,
        label = { Text(label) },
        singleLine = true,
        visualTransformation = PasswordVisualTransformation(),
        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password),
        modifier = Modifier.fillMaxWidth(),
    )
}

@Composable
private fun SetUpAppDialog(
    enrolment: AppEnrolment,
    onTurnOn: (code: String, onFailed: (String) -> Unit) -> Unit,
    onDismiss: () -> Unit,
) {
    val context = LocalContext.current
    var code by remember { mutableStateOf("") }
    var error by remember { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(false) }
    AlertDialog(
        onDismissRequest = onDismiss,
        properties = KeepOpen,
        title = { Text("Set up an authenticator app") },
        text = {
            Column(
                verticalArrangement = Arrangement.spacedBy(12.dp),
                modifier = Modifier.verticalScroll(rememberScrollState()),
            ) {
                Text("Scan this code with your authenticator app, or open it in the app on this phone.")
                QrCode(enrolment.qr, Modifier.align(Alignment.CenterHorizontally))
                TextButton(
                    onClick = { if (!openLink(context, enrolment.uri)) error = "No authenticator app on this phone opens it." },
                    modifier = Modifier.align(Alignment.CenterHorizontally),
                ) { Text("Open in authenticator app") }
                Text("Can't scan it? Enter this key instead:")
                SecretText(enrolment.secret)
                OutlinedTextField(
                    value = code,
                    onValueChange = { code = it },
                    label = { Text("Code from the app") },
                    singleLine = true,
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.NumberPassword),
                    isError = error != null,
                    supportingText = error?.let { message -> { Text(message) } },
                    modifier = Modifier.fillMaxWidth(),
                )
            }
        },
        confirmButton = {
            TextButton(
                enabled = !busy && code.isNotBlank(),
                onClick = {
                    busy = true
                    error = null
                    onTurnOn(code) {
                        error = it
                        busy = false
                    }
                },
            ) { Text(if (busy) "Turning on…" else "Turn on") }
        },
        dismissButton = { TextButton(onClick = onDismiss) { Text("Cancel") } },
    )
}

/** A QR code, black on white with its quiet zone, whatever the theme, so apps can read it. */
@Composable
private fun QrCode(matrix: QrMatrix, modifier: Modifier = Modifier) {
    val modules = matrix.size.toInt()
    Canvas(
        modifier
            .size(QR_SIZE)
            .background(Color.White)
            .semantics { contentDescription = "QR code for your authenticator app" },
    ) {
        val cell = size.width / (modules + 2 * QR_QUIET_MODULES)
        val start = cell * QR_QUIET_MODULES
        for (y in 0 until modules) {
            for (x in 0 until modules) {
                if (matrix.dark[y * modules + x]) {
                    drawRect(
                        Color.Black,
                        topLeft = Offset(start + x * cell, start + y * cell),
                        size = Size(cell, cell),
                    )
                }
            }
        }
    }
}

@Composable
private fun SecretText(text: String) {
    Surface(
        color = MaterialTheme.colorScheme.surfaceContainerHighest,
        shape = RoundedCornerShape(SECRET_CORNER),
        modifier = Modifier.fillMaxWidth(),
    ) {
        SelectionContainer {
            Text(
                text,
                fontFamily = FontFamily.Monospace,
                style = MaterialTheme.typography.bodyLarge,
                modifier = Modifier.padding(12.dp),
            )
        }
    }
}

@Composable
private fun ConfirmRemoval(
    title: String,
    text: String,
    onRemove: (onFailed: (String) -> Unit) -> Unit,
    onDismiss: () -> Unit,
) {
    var error by remember { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(false) }
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(title) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(text)
                error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
            }
        },
        confirmButton = {
            TextButton(
                enabled = !busy,
                colors = ButtonDefaults.textButtonColors(contentColor = MaterialTheme.colorScheme.error),
                onClick = {
                    busy = true
                    error = null
                    onRemove {
                        error = it
                        busy = false
                    }
                },
            ) { Text("Remove") }
        },
        dismissButton = { TextButton(onClick = onDismiss) { Text("Cancel") } },
    )
}

/** Codes or a key shown once, with ways to keep them; it closes only once they are kept. */
@Composable
internal fun SecretDialog(
    title: String,
    note: String,
    secret: String,
    fileName: String,
    fileText: String,
    done: String,
    tell: (String) -> Unit,
    onDone: () -> Unit,
) {
    val context = LocalContext.current
    val save = rememberLauncherForActivityResult(ActivityResultContracts.CreateDocument("text/plain")) { uri ->
        if (uri == null) return@rememberLauncherForActivityResult
        val written = runCatching {
            context.contentResolver.openOutputStream(uri)?.use { it.write(fileText.toByteArray()) }
        }
        tell(if (written.isSuccess) "Saved." else "Could not save the file.")
    }
    AlertDialog(
        onDismissRequest = {},
        properties = DialogProperties(dismissOnClickOutside = false, dismissOnBackPress = false),
        title = { Text(title) },
        text = {
            Column(
                verticalArrangement = Arrangement.spacedBy(12.dp),
                modifier = Modifier.verticalScroll(rememberScrollState()),
            ) {
                Text(note)
                SecretText(secret)
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    TextButton(onClick = {
                        copySecret(context, title, secret)
                        tell("Copied.")
                    }) { Text("Copy") }
                    TextButton(onClick = { save.launch(fileName) }) { Text("Save…") }
                }
            }
        },
        confirmButton = { TextButton(onClick = onDone) { Text(done) } },
    )
}

/** Copies [secret], marked sensitive so the keyboard and the clipboard preview do not show it. */
private fun copySecret(context: Context, label: String, secret: String) {
    val clip = ClipData.newPlainText(label, secret)
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
        clip.description.extras = PersistableBundle().apply {
            putBoolean(ClipDescription.EXTRA_IS_SENSITIVE, true)
        }
    }
    context.getSystemService(ClipboardManager::class.java)?.setPrimaryClip(clip)
}

@Composable
internal fun ConfirmItsYouDialog(
    client: CoreClient,
    confirming: Confirming,
    onConfirmed: () -> Unit,
    onOpenWeb: () -> Unit,
    onDismiss: () -> Unit,
) {
    val byPassword = ConfirmMethod.PASSWORD in confirming.methods
    val byCode = ConfirmMethod.CODE in confirming.methods
    var useCode by remember { mutableStateOf(!byPassword && byCode) }
    var secret by remember { mutableStateOf("") }
    var error by remember { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(false) }
    val scope = rememberCoroutineScope()
    AlertDialog(
        onDismissRequest = onDismiss,
        properties = KeepOpen,
        title = { Text("Confirm it is you") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(confirming.detail)
                if (byPassword || byCode) {
                    OutlinedTextField(
                        value = secret,
                        onValueChange = { secret = it },
                        label = { Text(if (useCode) "Code from your authenticator app" else "Password") },
                        singleLine = true,
                        visualTransformation = PasswordVisualTransformation(),
                        keyboardOptions = KeyboardOptions(
                            keyboardType = if (useCode) KeyboardType.NumberPassword else KeyboardType.Password,
                        ),
                        isError = error != null,
                        supportingText = error?.let { message -> { Text(message) } },
                        modifier = Modifier.fillMaxWidth(),
                    )
                    if (byPassword && byCode) {
                        TextButton(onClick = {
                            useCode = !useCode
                            secret = ""
                        }) {
                            Text(if (useCode) "Use your password instead" else "Use a code from your authenticator app")
                        }
                    }
                } else {
                    Text(NO_PASSKEY_HERE)
                }
            }
        },
        confirmButton = {
            if (byPassword || byCode) {
                TextButton(
                    enabled = !busy && secret.isNotEmpty(),
                    onClick = {
                        busy = true
                        error = null
                        scope.launch {
                            try {
                                if (useCode) client.confirmWithCode(secret) else client.confirmWithPassword(secret)
                                onConfirmed()
                            } catch (e: CoreException) {
                                error = e.sentence()
                                busy = false
                            }
                        }
                    },
                ) { Text(if (busy) "Confirming…" else "Confirm") }
            } else {
                TextButton(onClick = onOpenWeb) { Text("Open web app") }
            }
        },
        dismissButton = { TextButton(onClick = onDismiss) { Text("Cancel") } },
    )
}

/** Where adding an encryption key or making a recovery key is. */
private sealed interface KeyStage {
    data object Form : KeyStage
    data object Working : KeyStage
    data class Shown(val recoveryKey: String) : KeyStage
}

/**
 * Adds an encryption key ([adding]) or makes a new recovery key. With keys registered, one of
 * them opens the others first (or the recovery key does); then the security key is asked, step by
 * step, as [KeyPrompt] says.
 */
@Composable
private fun EncryptionKeyDialog(
    client: CoreClient,
    keys: EncryptionKeys,
    adding: Boolean,
    send: (prepared: PreparedUnlocker, onSent: () -> Unit, onFailed: (String) -> Unit) -> Unit,
    onDone: (name: String) -> Unit,
    onDismiss: () -> Unit,
    tell: (String) -> Unit = {},
) {
    val context = LocalContext.current
    val activity = remember(context) { context.activity() }
    val finder = remember(activity) { activity?.let(::KeyFinder) }
    val prompt = remember { KeyPrompt() }
    DisposableEffect(finder) {
        finder?.start()
        onDispose {
            prompt.cancel()
            finder?.stop()
        }
    }
    val scope = rememberCoroutineScope()
    var stage by remember { mutableStateOf<KeyStage>(KeyStage.Form) }
    var name by remember { mutableStateOf("") }
    var byRecovery by remember { mutableStateOf(keys.keys.isEmpty() && keys.recoveryKeyAddedAt != null) }
    var recovery by remember { mutableStateOf("") }
    var pin by remember { mutableStateOf("") }
    var error by remember { mutableStateOf<String?>(null) }
    val opens = keys.keys.isNotEmpty() || keys.recoveryKeyAddedAt != null
    // Signed in by an IP address, no key can be made; say so before the key is asked anything.
    val siteError = remember(client, adding) {
        if (adding) runCatching { client.encryptionKeySite() }.exceptionOrNull()?.let { (it as? CoreException)?.sentence() ?: it.message } else null
    }

    val start = start@{
        val ring = finder?.let { KeyRing(it, prompt, keys.keys) } ?: return@start
        error = null
        stage = KeyStage.Working
        scope.launch {
            try {
                val opener = when {
                    byRecovery -> VaultOpener.RecoveryKey(recovery)
                    keys.keys.isEmpty() -> null
                    else -> VaultOpener.Key(withContext(Dispatchers.IO) { ring.which() }.id)
                }
                val prepared = if (adding) {
                    client.prepareEncryptionKey(name, opener, ring)
                } else {
                    client.prepareRecoveryKey(opener ?: return@launch, ring)
                }
                prompt.tell("Saving…")
                send(prepared, {
                    val shown = prepared.recoveryKey()
                    if (shown != null) stage = KeyStage.Shown(shown) else onDone(name.trim())
                }) {
                    error = it
                    stage = KeyStage.Form
                }
            } catch (_: KeyFailure.Cancelled) {
                stage = KeyStage.Form
            } catch (_: CoreException.Cancelled) {
                stage = KeyStage.Form
            } catch (e: KeyFailure.Failed) {
                error = e.detail
                stage = KeyStage.Form
            } catch (e: CoreException) {
                error = e.sentence()
                stage = KeyStage.Form
            } finally {
                prompt.reset()
                pin = ""
            }
        }
        Unit
    }

    when (val now = stage) {
        is KeyStage.Shown -> SecretDialog(
            title = "Your recovery key",
            note = RECOVERY_KEY_NOTE,
            secret = now.recoveryKey,
            fileName = RECOVERY_KEY_FILE,
            fileText = "Home Space recovery key\n\n${now.recoveryKey}\n",
            done = "I saved it",
            tell = tell,
            onDone = { onDone("") },
        )
        else -> AlertDialog(
            onDismissRequest = {},
            properties = DialogProperties(dismissOnClickOutside = false),
            title = { Text(if (adding) "Add an encryption key" else if (keys.recoveryKeyAddedAt != null) "Replace the recovery key" else "Create a recovery key") },
            text = {
                Column(
                    verticalArrangement = Arrangement.spacedBy(12.dp),
                    modifier = Modifier.verticalScroll(rememberScrollState()),
                ) {
                    if (now == KeyStage.Working) {
                        KeySteps(prompt, pin, onPin = { pin = it })
                    } else {
                        Text(explain(adding, keys, nfc = finder?.nfc == true))
                        if (adding) {
                            OutlinedTextField(
                                value = name,
                                onValueChange = { name = it },
                                label = { Text("Name, such as YubiKey 5C") },
                                singleLine = true,
                                modifier = Modifier.fillMaxWidth(),
                            )
                        }
                        if (opens && byRecovery) {
                            OutlinedTextField(
                                value = recovery,
                                onValueChange = { recovery = it },
                                label = { Text("Recovery key") },
                                singleLine = true,
                                visualTransformation = PasswordVisualTransformation(),
                                modifier = Modifier.fillMaxWidth(),
                            )
                        }
                        if (keys.keys.isNotEmpty() && keys.recoveryKeyAddedAt != null) {
                            TextButton(onClick = { byRecovery = !byRecovery }) {
                                Text(if (byRecovery) "Use one of your keys instead" else "Use the recovery key instead")
                            }
                        }
                        if (finder == null) Text("Security keys need the app in front.", color = MaterialTheme.colorScheme.error)
                        siteError?.let { Text(it, color = MaterialTheme.colorScheme.error) }
                    }
                    error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
                }
            },
            confirmButton = {
                if (now == KeyStage.Working) {
                    if (prompt.pinOf != null) TextButton(
                        enabled = pin.isNotEmpty(),
                        onClick = {
                            prompt.submitPin(pin)
                            pin = ""
                        },
                    ) { Text("Continue") }
                } else {
                    TextButton(
                        enabled = finder != null && siteError == null && (!adding || name.isNotBlank()) && (!byRecovery || recovery.isNotBlank()) &&
                            (adding || opens),
                        onClick = start,
                    ) { Text(if (adding) "Add" else "Create") }
                }
            },
            dismissButton = {
                TextButton(onClick = {
                    if (now == KeyStage.Working) prompt.cancel() else onDismiss()
                }) { Text("Cancel") }
            },
        )
    }
}

private fun explain(adding: Boolean, keys: EncryptionKeys, nfc: Boolean): String = when {
    !adding ->
        "A recovery key opens your protected folders if you lose your security keys. " +
            (if (keys.recoveryKeyAddedAt != null) "The new one replaces the one you have. " else "") +
            "One of your encryption keys opens your folders first."
    keys.keys.isEmpty() && keys.recoveryKeyAddedAt == null ->
        (if (nfc) "Plug in the key to add or hold it to the back of the phone. " else "Plug in the key to add. ") +
            "It needs a PIN; you touch it " +
            "twice: once to make its encryption key, once to check it."
    else ->
        "A key you already have opens your encryption keys, or the recovery key does; then the " +
            "new key is added. Have both at hand: the app says when to " +
            (if (nfc) "plug in or hold up each. " else "plug in each. ") +
            "The new key needs a PIN."
}

/** What the security key step says, and its PIN when it asks for one. */
@Composable
internal fun KeySteps(prompt: KeyPrompt, pin: String, onPin: (String) -> Unit) {
    val asked = prompt.pinOf
    if (asked != null) {
        Text("Enter the PIN of “$asked”.")
        OutlinedTextField(
            value = pin,
            onValueChange = onPin,
            label = { Text("PIN of “$asked”") },
            singleLine = true,
            visualTransformation = PasswordVisualTransformation(),
            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.NumberPassword),
            isError = prompt.pinError != null,
            supportingText = prompt.pinError?.let { message -> { Text(message) } },
            modifier = Modifier.fillMaxWidth(),
        )
    } else {
        Text(prompt.line ?: "Looking for your security key…")
        LinearProgressIndicator(Modifier.fillMaxWidth())
    }
}

internal tailrec fun Context.activity(): Activity? = when (this) {
    is Activity -> this
    is ContextWrapper -> baseContext.activity()
    else -> null
}
