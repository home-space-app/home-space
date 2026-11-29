package app.homespace.android

import android.app.Activity
import android.hardware.usb.UsbConstants
import android.hardware.usb.UsbDevice
import android.hardware.usb.UsbManager
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.util.Base64
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import com.yubico.yubikit.android.YubiKitManager
import com.yubico.yubikit.android.transport.nfc.NfcConfiguration
import com.yubico.yubikit.android.transport.nfc.NfcNotAvailable
import com.yubico.yubikit.android.transport.usb.DeviceFilter
import com.yubico.yubikit.android.transport.usb.UsbConfiguration
import com.yubico.yubikit.android.transport.usb.UsbYubiKeyDevice
import com.yubico.yubikit.core.YubiKeyConnection
import com.yubico.yubikit.core.YubiKeyDevice
import com.yubico.yubikit.core.fido.CtapException
import com.yubico.yubikit.core.fido.FidoConnection
import com.yubico.yubikit.core.smartcard.SmartCardConnection
import com.yubico.yubikit.fido.ctap.ClientPin
import com.yubico.yubikit.fido.ctap.Ctap2Session
import com.yubico.yubikit.fido.ctap.PinUvAuthProtocol
import com.yubico.yubikit.fido.ctap.PinUvAuthProtocolV1
import com.yubico.yubikit.fido.ctap.PinUvAuthProtocolV2
import com.yubico.yubikit.fido.webauthn.AuthenticatorData
import java.io.IOException
import java.nio.ByteBuffer
import java.security.SecureRandom
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Job
import kotlinx.coroutines.TimeoutCancellationException
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.job
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import uniffi.homespace_core.EncryptionKey
import uniffi.homespace_core.KeyFailure
import uniffi.homespace_core.SecurityKeys
import kotlin.time.Duration.Companion.milliseconds

/** How long a step waits for a key to be plugged in or held to the phone, as on the desktop. */
private const val PLUG_IN_MILLIS = 120_000L
/** How long a held key may take to answer over NFC before the tap counts as lost. */
private const val NFC_TIMEOUT_MILLIS = 10_000
private const val CHALLENGE_BYTES = 32
private const val USER_ID_BYTES = 16
private const val SECRET_BYTES = 32
/** Authenticator data flag: the credential may be backed up, as a passkey that syncs is. */
private const val BACKUP_ELIGIBLE = 0x08
private const val COSE_ES256 = -7
private const val COSE_EDDSA = -8
private const val RP_NAME = "Home Space"
private const val USER_NAME = "Home Space encryption key"
private const val HMAC_SECRET = "hmac-secret"
private const val NO_HMAC_SECRET = "This security key cannot protect folders: it lacks the hmac-secret feature."
private const val NO_PIN =
    "This security key has no PIN. Set one first, for example with Yubico Authenticator, then try again."
/** Stands for the new key, which has no name on the server yet. */
private const val NEW_KEY = "the new key"

/** What the security key step shows: the line saying what to do, and the PIN it asks for. */
@Stable
class KeyPrompt {
    /** What to do now, such as `Touch “YubiKey”.`; `null` before anything is asked. */
    var line by mutableStateOf<String?>(null)
        private set

    /** The key whose PIN is asked, while it is. */
    var pinOf by mutableStateOf<String?>(null)
        private set

    /** Why the PIN is asked again, such as a wrong PIN. */
    var pinError by mutableStateOf<String?>(null)
        private set

    @Volatile private var answer: CompletableDeferred<String>? = null
    @Volatile private var job: Job? = null

    /** The PIN the user typed. */
    fun submitPin(pin: String) {
        answer?.complete(pin)
    }

    /** Stops what waits for the key; the call fails with [KeyFailure.Cancelled]. */
    fun cancel() {
        job?.cancel()
    }

    internal fun attach(job: Job?) {
        this.job = job
    }

    internal fun tell(line: String) = onMain {
        this.line = line
        pinOf = null
    }

    internal suspend fun askPin(name: String, error: String?): String {
        val answer = CompletableDeferred<String>()
        this.answer = answer
        onMain {
            pinOf = name
            pinError = error
        }
        try {
            return answer.await()
        } finally {
            this.answer = null
            onMain { pinOf = null }
        }
    }

    internal fun reset() = onMain {
        line = null
        pinOf = null
        pinError = null
    }
}

private val mainThread = Handler(Looper.getMainLooper())

/** Compose state is changed on the main thread; the key is waited for on another. */
private fun onMain(change: () -> Unit) {
    if (Looper.myLooper() == Looper.getMainLooper()) change() else mainThread.post(change)
}

/** Takes any USB device with a HID interface, as FIDO keys have, whoever made it. */
private class HidKeys : DeviceFilter() {
    override fun checkUsbDevice(manager: UsbManager, device: UsbDevice): Boolean =
        (0 until device.interfaceCount).any {
            device.getInterface(it).interfaceClass == UsbConstants.USB_CLASS_HID
        }
}

/**
 * The security keys plugged in or held to the phone while a step that needs one is shown.
 * Start it when the step shows and stop it when it closes: NFC is read only while it runs.
 */
class KeyFinder(val activity: Activity) {
    private val manager = YubiKitManager(activity)
    private val found = Channel<YubiKeyDevice>(Channel.UNLIMITED)

    /** The key plugged in over USB, if any. */
    @Volatile var plugged: UsbYubiKeyDevice? = null
        private set

    /** Whether the phone reads keys over NFC. */
    var nfc = false
        private set

    fun start() {
        manager.startUsbDiscovery(UsbConfiguration().handlePermissions(true).setDeviceFilter(HidKeys())) { device ->
            plugged = device
            device.setOnClosed { if (plugged === device) plugged = null }
            found.trySend(device)
        }
        nfc = try {
            manager.startNfcDiscovery(NfcConfiguration().timeout(NFC_TIMEOUT_MILLIS), activity) { device ->
                found.trySend(device)
            }
            true
        } catch (_: NfcNotAvailable) {
            false
        }
    }

    fun stop() {
        manager.stopUsbDiscovery()
        if (nfc) manager.stopNfcDiscovery(activity)
    }

    /** The next key plugged in or held to the phone. */
    internal suspend fun next(): YubiKeyDevice = found.receive()

    /** Forgets keys seen before now, so the next one is one the user just offered. */
    internal fun forgetSeen() {
        while (found.tryReceive().isSuccess) {
            // Drop it.
        }
    }
}

/** A key with a CTAP2 session open on it. */
private class Opened(val device: YubiKeyDevice, val connection: YubiKeyConnection, val session: Ctap2Session) {
    val overNfc get() = device !is UsbYubiKeyDevice

    fun close() = runCatching { connection.close() }
}

private fun open(device: YubiKeyDevice): Opened? = try {
    if (device is UsbYubiKeyDevice) {
        val connection = device.openConnection(FidoConnection::class.java)
        Opened(device, connection, Ctap2Session(connection))
    } else {
        val connection = device.openConnection(SmartCardConnection::class.java)
        Opened(device, connection, Ctap2Session(connection))
    }
} catch (_: Exception) {
    null
}

private fun failed(detail: String) = KeyFailure.Failed(detail)

private fun ByteArray.key(): String = Base64.encodeToString(this, Base64.NO_WRAP)

private fun random(size: Int) = ByteArray(size).also { SecureRandom().nextBytes(it) }

private fun descriptor(id: ByteArray) = mapOf("type" to "public-key", "id" to id)

/**
 * The user's security keys, and this phone's own key, as `mobile-core` asks for them while it
 * adds an encryption key or makes a recovery key. Every call blocks the thread it runs on until
 * the key answered, saying in [prompt] what to do: plug in or hold up which key, its PIN, a
 * touch; or the phone's fingerprint or face check.
 */
class KeyRing(
    private val finder: KeyFinder,
    private val prompt: KeyPrompt,
    /** The user's encryption keys, to name them and to tell them from a new one. */
    private val keys: List<EncryptionKey>,
    /** What the fingerprint or face check says it is for, such as Unlock “Taxes”. */
    private val reason: String = "Open your encryption keys",
    /** The check's button for another way; "Use a security key" when the user has one. */
    private val otherWay: String? = null,
) : SecurityKeys {
    /** The ones on security keys, which a plugged-in or held-up key is looked for among. */
    private val securityKeys = keys.onSecurityKeys()

    /** The key [makePhoneKey] made in this step, to delete it again if the step fails. */
    @Volatile var madePhoneKey: ByteArray? = null
        private set
    /** The PIN typed for each key in this step, by credential, so it is asked once. */
    private val pins = HashMap<String, String>()
    /** The credential made for the new key. */
    private var made: ByteArray? = null

    /**
     * Waits for one of the user's encryption keys to be plugged in or held up, and says which:
     * no PIN, no touch. With several plugged in, the first that answers.
     */
    fun which(): EncryptionKey {
        val theirs = securityKeys.map { it.credentialId to it.rpId }
        val ask = plugIn("one of your encryption keys", quoted = false)
        val credential = blocking {
            val opened = find(ask, "This security key is not one of your encryption keys. $ask") {
                holding(it, theirs) != null
            }
            try {
                holding(opened.session, theirs)
            } finally {
                opened.close()
            }
        }
        return keys.firstOrNull { it.credentialId.contentEquals(credential) }
            ?: throw failed("This security key is not one of your encryption keys.")
    }

    override fun hmacSecret(credentialId: ByteArray, rpId: String, salt: ByteArray): ByteArray = blocking {
        val name = nameOf(credentialId)
        val id = credentialId.key()
        pinFirst(name, id)
        val ask = plugIn(name)
        val opened = find(ask, "This security key is not “$name”. $ask") {
            holding(it, listOf(credentialId to rpId)) != null
        }
        withPin(name, id, opened) { pin, key ->
            prompt.tell(touch(name, key))
            secret(key.session, credentialId, rpId, salt, pin)
        }
    }

    override fun phoneSecret(keyName: ByteArray, salt: ByteArray): ByteArray {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) throw KeyFailure.PhoneKeyGone()
        val other = otherWay ?: if (securityKeys.isEmpty()) "Cancel" else "Use a security key"
        return blocking {
            prompt.tell("Confirm with your fingerprint or face.")
            PhoneKeys.secret(finder.activity, keyName, salt, reason, other)
        }
    }

    override fun makePhoneKey(): ByteArray {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) {
            throw failed("This phone needs Android 11 or later to be an encryption key.")
        }
        return PhoneKeys.make(finder.activity).also { madePhoneKey = it }
    }

    override fun makeCredential(rpId: String, existing: List<ByteArray>): ByteArray {
        val theirs = securityKeys.map { it.credentialId to it.rpId }
        val credential = blocking {
            val holder = finder.plugged?.let(::open)?.let { opened ->
                try {
                    runCatching { holding(opened.session, theirs) }.getOrNull()
                } finally {
                    opened.close()
                }
            }
            pinFirst(NEW_KEY, NEW_KEY)
            val add = plugIn(NEW_KEY, quoted = false)
            val opened = find(
                ask = holder?.let { "Unplug “${nameOf(it)}” and plug in the new key." } ?: add,
                wrong = "This security key is one of your encryption keys already. $add",
            ) { holding(it, theirs) == null }
            check(opened.session)
            withPin(NEW_KEY, NEW_KEY, opened) { pin, key ->
                prompt.tell(touch(NEW_KEY, key, quoted = false))
                make(key.session, rpId, existing, pin)
            }
        }
        // Asked for next, to check the new key: its PIN is known by then.
        pins.remove(NEW_KEY)?.let { pins[credential.key()] = it }
        made = credential
        return credential
    }

    /** Over NFC the key is held up only for the work itself, so its PIN is asked before. */
    private suspend fun pinFirst(name: String, credential: String) {
        if (finder.nfc && finder.plugged == null && pins[credential] == null) {
            pins[credential] = prompt.askPin(name, null)
        }
    }

    private fun plugIn(name: String, quoted: Boolean = true): String {
        val shown = if (quoted) "“$name”" else name
        return if (finder.nfc) "Plug in $shown or hold it to the back of the phone." else "Plug in $shown."
    }

    private fun nameOf(credential: ByteArray): String =
        keys.firstOrNull { it.credentialId.contentEquals(credential) }?.name
            ?: if (made?.contentEquals(credential) == true) NEW_KEY else "your security key"

    private fun touch(name: String, key: Opened, quoted: Boolean = name != NEW_KEY): String {
        val shown = if (quoted) "“$name”" else name
        return if (key.overNfc) "Hold $shown to the phone until it is done." else "Touch $shown."
    }

    /** Runs [work] on this thread until it is done; fails with [KeyFailure.Cancelled] when cancelled. */
    private fun <T> blocking(work: suspend () -> T): T = try {
        runBlocking {
            prompt.attach(coroutineContext.job)
            work()
        }
    } catch (_: TimeoutCancellationException) {
        throw failed("No security key was plugged in in time.")
    } catch (_: CancellationException) {
        throw KeyFailure.Cancelled()
    } catch (e: IOException) {
        throw failed("The security key did not answer: ${e.message.orEmpty()}")
    } catch (e: CtapException) {
        throw failed(ctapMessage(e))
    } finally {
        prompt.attach(null)
    }

    /**
     * Waits for a key that [fits], saying [ask] meanwhile and [wrong] for one offered that does
     * not, and opens it.
     */
    private suspend fun find(ask: String, wrong: String, fits: (Ctap2Session) -> Boolean): Opened =
        withTimeout(PLUG_IN_MILLIS.milliseconds) {
            prompt.tell(ask)
            finder.plugged?.let(::open)?.let { opened ->
                if (fits(opened.session)) return@withTimeout opened
                opened.close()
            }
            finder.forgetSeen()
            while (true) {
                val opened = open(finder.next()) ?: continue
                if (fits(opened.session)) return@withTimeout opened
                opened.close()
                prompt.tell(wrong)
            }
            @Suppress("UNREACHABLE_CODE")
            error("unreachable")
        }

    /**
     * Runs [action] with the key and its PIN, asked once per step; a wrong PIN asks again. Over
     * NFC the key left the phone while the PIN was typed, so it is held up again first.
     */
    private suspend fun <T> withPin(
        name: String,
        credential: String,
        opened: Opened,
        action: suspend (pin: String, key: Opened) -> T,
    ): T {
        var error: String? = null
        var key = opened
        try {
            while (true) {
                val known = pins[credential]
                val pin = known ?: prompt.askPin(name, error)
                if (known == null && key.overNfc) {
                    prompt.tell("Hold ${if (name == NEW_KEY) name else "“$name”"} to the phone again.")
                    key.close()
                    finder.forgetSeen()
                    key = withTimeout(PLUG_IN_MILLIS.milliseconds) { nextOpened() }
                }
                try {
                    val done = action(pin, key)
                    pins[credential] = pin
                    return done
                } catch (e: CtapException) {
                    pins.remove(credential)
                    if (e.ctapError != CtapException.ERR_PIN_INVALID) throw e
                    error = wrongPin(key)
                }
            }
        } finally {
            key.close()
        }
    }

    private suspend fun nextOpened(): Opened {
        while (true) {
            open(finder.next())?.let { return it }
        }
    }

    private fun wrongPin(key: Opened): String {
        val left = runCatching {
            ClientPin(key.session, protocolFor(key.session)).pinRetries.count
        }.getOrNull()
        return if (left == null) "Wrong PIN." else "Wrong PIN. $left tries left before the key blocks its PIN."
    }
}

/** The credential of [credentials] that the key holds, asked without a PIN or a touch. */
private fun holding(session: Ctap2Session, credentials: List<Pair<ByteArray, String>>): ByteArray? {
    for ((rpId, group) in credentials.groupBy({ it.second }, { it.first })) {
        val found = try {
            session.getAssertions(
                rpId, random(CHALLENGE_BYTES), group.map(::descriptor), null, mapOf("up" to false),
                null, null, null,
            )
        } catch (e: CtapException) {
            if (e.ctapError == CtapException.ERR_NO_CREDENTIALS) continue
            throw e
        }
        val first = found.firstOrNull() ?: continue
        // A key may leave the credential out when only one was asked for.
        val id = first.credential?.get("id") as? ByteArray ?: group.singleOrNull() ?: continue
        group.firstOrNull { it.contentEquals(id) }?.let { return it }
    }
    return null
}

private fun protocolFor(session: Ctap2Session): PinUvAuthProtocol =
    if (session.cachedInfo.pinUvAuthProtocols.contains(PinUvAuthProtocolV2.VERSION)) {
        PinUvAuthProtocolV2()
    } else {
        PinUvAuthProtocolV1()
    }

/** Refuses a key that cannot hold an encryption key. */
private fun check(session: Ctap2Session) {
    val info = session.cachedInfo
    if (!info.extensions.contains(HMAC_SECRET)) throw failed(NO_HMAC_SECRET)
    if (info.options["clientPin"] != true) throw failed(NO_PIN)
}

/** The `hmac-secret` of [credentialId] for [salt], with the PIN: one touch. */
private fun secret(session: Ctap2Session, credentialId: ByteArray, rpId: String, salt: ByteArray, pin: String): ByteArray {
    val clientPin = ClientPin(session, protocolFor(session))
    val token = clientPin.getPinToken(pin.toCharArray(), ClientPin.PIN_PERMISSION_GA, rpId)
    val protocol = clientPin.pinUvAuth
    val shared = clientPin.sharedSecret
    val encrypted = protocol.encrypt(shared.second, salt)
    val extension = mutableMapOf(
        1 to shared.first,
        2 to encrypted,
        3 to protocol.authenticate(shared.second, encrypted),
    )
    if (protocol.version > 1) extension[4] = protocol.version
    val hash = random(CHALLENGE_BYTES)
    val assertions = session.getAssertions(
        rpId, hash, listOf(descriptor(credentialId)), mapOf(HMAC_SECRET to extension), null,
        protocol.authenticate(token, hash), protocol.version, null,
    )
    val data = AuthenticatorData.parseFrom(ByteBuffer.wrap(assertions.first().authenticatorData))
    val output = data.extensions?.get(HMAC_SECRET) as? ByteArray ?: throw failed(NO_HMAC_SECRET)
    return protocol.decrypt(shared.second, output).copyOf(SECRET_BYTES)
}

/** Makes a credential with `hmac-secret` for [rpId], with the PIN: one touch. Returns its id. */
private fun make(session: Ctap2Session, rpId: String, exclude: List<ByteArray>, pin: String): ByteArray {
    val clientPin = ClientPin(session, protocolFor(session))
    val token = clientPin.getPinToken(pin.toCharArray(), ClientPin.PIN_PERMISSION_MC, rpId)
    val protocol = clientPin.pinUvAuth
    val hash = random(CHALLENGE_BYTES)
    val made = session.makeCredential(
        hash,
        mapOf("id" to rpId, "name" to RP_NAME),
        mapOf("id" to random(USER_ID_BYTES), "name" to USER_NAME, "displayName" to USER_NAME),
        listOf(COSE_ES256, COSE_EDDSA).map { mapOf("type" to "public-key", "alg" to it) },
        exclude.map(::descriptor).ifEmpty { null },
        mapOf(HMAC_SECRET to true),
        mapOf("rk" to false),
        protocol.authenticate(token, hash),
        protocol.version,
        null,
        null,
    )
    val data = AuthenticatorData.parseFrom(ByteBuffer.wrap(made.authenticatorData))
    if (data.flags.toInt() and BACKUP_ELIGIBLE != 0) {
        throw failed("This is a passkey that syncs, not a security key. Use a hardware security key.")
    }
    if (data.extensions?.get(HMAC_SECRET) != true) throw failed(NO_HMAC_SECRET)
    return data.attestedCredentialData?.credentialId
        ?: throw failed("The security key did not answer with a credential.")
}

/** What a refusal of the key means for the user. */
private fun ctapMessage(e: CtapException): String = when (e.ctapError) {
    CtapException.ERR_PIN_BLOCKED ->
        "The PIN of this security key is blocked after too many wrong tries. Only resetting the key unblocks it, which deletes its encryption keys."
    CtapException.ERR_PIN_AUTH_BLOCKED ->
        "Too many wrong PINs in a row. Unplug the key, plug it in again and retry."
    CtapException.ERR_PIN_NOT_SET -> NO_PIN
    CtapException.ERR_CREDENTIAL_EXCLUDED -> "This security key is one of your encryption keys already."
    CtapException.ERR_USER_ACTION_TIMEOUT, CtapException.ERR_ACTION_TIMEOUT, CtapException.ERR_KEEPALIVE_CANCEL ->
        "The security key was not touched in time."
    CtapException.ERR_UNSUPPORTED_EXTENSION -> NO_HMAC_SECRET
    else -> "The security key refused (${e.errorName})."
}
