package app.homespace.android

import android.app.Activity
import android.content.Context
import android.content.pm.PackageManager
import android.hardware.biometrics.BiometricManager
import android.hardware.biometrics.BiometricPrompt
import android.os.Build
import android.os.CancellationSignal
import android.provider.Settings
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyInfo
import android.security.keystore.KeyPermanentlyInvalidatedException
import android.security.keystore.KeyProperties
import android.security.keystore.StrongBoxUnavailableException
import androidx.annotation.RequiresApi
import java.security.KeyStore
import java.util.UUID
import javax.crypto.KeyGenerator
import javax.crypto.Mac
import javax.crypto.SecretKey
import javax.crypto.SecretKeyFactory
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import uniffi.homespace_core.CoreException
import uniffi.homespace_core.EncryptionKey
import uniffi.homespace_core.KeyFailure
import uniffi.homespace_core.VaultOpener

private const val KEYSTORE = "AndroidKeyStore"
/** What this app's phone keys are called in the Keystore, followed by a random id. */
private const val PREFIX = "homespace-vault-"
private const val HMAC = "HmacSHA256"
/** The longest name the server takes for an encryption key. */
private const val MAX_NAME = 64
/** The code of the core's failure when this phone's key is gone (`PHONE_KEY_GONE_CODE`). */
internal const val PHONE_KEY_GONE = "phone-key-gone"

/** Whether this phone can be an encryption key. */
internal enum class PhoneKeyReadiness {
    /** It has secure hardware and a strong fingerprint or face unlock set up. */
    READY,

    /** It could, once a fingerprint or face unlock is set up. */
    NOT_ENROLLED,

    /** Not on this phone: an Android before 11, or no strong biometrics. */
    UNAVAILABLE,
}

/** Where one of the user's phone keys stands on this phone. */
internal enum class PhoneKeyState {
    /** In this phone's Keystore and usable after a fingerprint or face check. */
    WORKS,

    /** In the Keystore, but a fingerprint or face was added or removed since: it never works again. */
    GONE,

    /** Not on this phone: another phone's, or this app was reinstalled. */
    ELSEWHERE,
}

/**
 * This phone as an encryption key: an HMAC-SHA256 key in its secure hardware (StrongBox, the
 * security chip, when the phone has one; the Keystore's TEE otherwise) that never leaves it and
 * works only right after a strong fingerprint or face check, one check per use. Its HMAC of the
 * unlocker's salt stands in for a security key's hmac-secret. A new fingerprint or face
 * invalidates it for good; the user's security keys and recovery key still open everything.
 */
internal object PhoneKeys {
    fun readiness(context: Context): PhoneKeyReadiness {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) return PhoneKeyReadiness.UNAVAILABLE
        val manager = context.getSystemService(BiometricManager::class.java) ?: return PhoneKeyReadiness.UNAVAILABLE
        return when (manager.canAuthenticate(BiometricManager.Authenticators.BIOMETRIC_STRONG)) {
            BiometricManager.BIOMETRIC_SUCCESS -> PhoneKeyReadiness.READY
            BiometricManager.BIOMETRIC_ERROR_NONE_ENROLLED -> PhoneKeyReadiness.NOT_ENROLLED
            else -> PhoneKeyReadiness.UNAVAILABLE
        }
    }

    /** Whether the phone has a security chip (StrongBox) for its keys. */
    fun hasSecurityChip(context: Context): Boolean =
        Build.VERSION.SDK_INT >= Build.VERSION_CODES.P &&
            context.packageManager.hasSystemFeature(PackageManager.FEATURE_STRONGBOX_KEYSTORE)

    /** What the phone is called, as the user named it in its settings, for its encryption key. */
    fun phoneName(context: Context): String {
        val named = Settings.Global.getString(context.contentResolver, Settings.Global.DEVICE_NAME)
        val name = named?.takeIf { it.isNotBlank() } ?: Build.MODEL
        return name.trim().take(MAX_NAME)
    }

    fun state(key: EncryptionKey): PhoneKeyState {
        if (!key.onPhone) return PhoneKeyState.ELSEWHERE
        val alias = alias(key.credentialId) ?: return PhoneKeyState.ELSEWHERE
        val secret = runCatching { load(alias) }.getOrNull() ?: return PhoneKeyState.ELSEWHERE
        return try {
            Mac.getInstance(HMAC).init(secret)
            PhoneKeyState.WORKS
        } catch (_: Exception) {
            // KeyPermanentlyInvalidatedException above all: a fingerprint or face changed.
            PhoneKeyState.GONE
        }
    }

    /** Makes a new key and returns its name, to store with the unlocker. Asks the user nothing. */
    @RequiresApi(Build.VERSION_CODES.R)
    fun make(context: Context): ByteArray {
        val alias = PREFIX + UUID.randomUUID()
        fun generate(strongBox: Boolean): SecretKey {
            val spec = KeyGenParameterSpec.Builder(alias, KeyProperties.PURPOSE_SIGN)
                .setUserAuthenticationRequired(true)
                .setUserAuthenticationParameters(0, KeyProperties.AUTH_BIOMETRIC_STRONG)
                .setInvalidatedByBiometricEnrollment(true)
                .setIsStrongBoxBacked(strongBox)
                .build()
            return KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_HMAC_SHA256, KEYSTORE).run {
                init(spec)
                generateKey()
            }
        }
        val key = try {
            try {
                generate(strongBox = hasSecurityChip(context))
            } catch (_: StrongBoxUnavailableException) {
                generate(strongBox = false)
            }
        } catch (e: Exception) {
            throw KeyFailure.Failed("This phone could not make an encryption key: " + e.message.orEmpty())
        }
        if (!inSecureHardware(key)) {
            delete(alias)
            throw KeyFailure.Failed("This phone keeps no keys in secure hardware, so it cannot be an encryption key.")
        }
        return alias.toByteArray(Charsets.UTF_8)
    }

    /** Deletes the key [keyName] from this phone, if it is here. */
    fun delete(keyName: ByteArray) {
        alias(keyName)?.let(::delete)
    }

    /**
     * The HMAC of [salt] with the key [keyName], after the user's fingerprint or face check,
     * which [activity] shows with [title], and [other] on its button for another way.
     * [KeyFailure.PhoneKeyGone] when the key is not here or no longer works;
     * [KeyFailure.Cancelled] when the user turned to another way.
     */
    @RequiresApi(Build.VERSION_CODES.R)
    suspend fun secret(activity: Activity, keyName: ByteArray, salt: ByteArray, title: String, other: String): ByteArray {
        val alias = alias(keyName) ?: throw KeyFailure.PhoneKeyGone()
        val secret = runCatching { load(alias) }.getOrNull() ?: throw KeyFailure.PhoneKeyGone()
        val mac = Mac.getInstance(HMAC)
        try {
            mac.init(secret)
        } catch (_: KeyPermanentlyInvalidatedException) {
            throw KeyFailure.PhoneKeyGone()
        }
        val answered = CompletableDeferred<Mac>()
        val cancel = CancellationSignal()
        val callback = object : BiometricPrompt.AuthenticationCallback() {
            override fun onAuthenticationSucceeded(result: BiometricPrompt.AuthenticationResult) {
                val checked = result.cryptoObject?.mac
                if (checked != null) {
                    answered.complete(checked)
                } else {
                    answered.completeExceptionally(KeyFailure.Failed("The phone did not unlock its key."))
                }
            }

            override fun onAuthenticationError(errorCode: Int, errString: CharSequence) {
                answered.completeExceptionally(
                    when (errorCode) {
                        BiometricPrompt.BIOMETRIC_ERROR_USER_CANCELED,
                        BiometricPrompt.BIOMETRIC_ERROR_CANCELED,
                        -> KeyFailure.Cancelled()
                        else -> KeyFailure.Failed(errString.toString())
                    },
                )
            }
        }
        try {
            withContext(Dispatchers.Main) {
                val executor = activity.mainExecutor
                BiometricPrompt.Builder(activity)
                    .setTitle(title)
                    .setSubtitle("With this phone's encryption key")
                    .setAllowedAuthenticators(BiometricManager.Authenticators.BIOMETRIC_STRONG)
                    .setNegativeButton(other, executor) { _, _ -> answered.completeExceptionally(KeyFailure.Cancelled()) }
                    .build()
                    .authenticate(BiometricPrompt.CryptoObject(mac), cancel, executor, callback)
            }
            return answered.await().doFinal(salt)
        } finally {
            if (!answered.isCompleted) cancel.cancel()
        }
    }

    private fun alias(keyName: ByteArray): String? =
        String(keyName, Charsets.UTF_8).takeIf { it.startsWith(PREFIX) }

    private fun keyStore(): KeyStore = KeyStore.getInstance(KEYSTORE).apply { load(null) }

    private fun load(alias: String): SecretKey? = keyStore().getKey(alias, null) as? SecretKey

    private fun delete(alias: String) {
        runCatching { keyStore().deleteEntry(alias) }
    }

    @Suppress("DEPRECATION")
    private fun inSecureHardware(key: SecretKey): Boolean {
        val info = runCatching {
            SecretKeyFactory.getInstance(key.algorithm, KEYSTORE).getKeySpec(key, KeyInfo::class.java) as KeyInfo
        }.getOrNull() ?: return false
        return if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            info.securityLevel == KeyProperties.SECURITY_LEVEL_STRONGBOX ||
                info.securityLevel == KeyProperties.SECURITY_LEVEL_TRUSTED_ENVIRONMENT ||
                info.securityLevel == KeyProperties.SECURITY_LEVEL_UNKNOWN_SECURE
        } else {
            info.isInsideSecureHardware
        }
    }
}

/** The user's encryption key that is this phone's and works here, if any. */
internal fun List<EncryptionKey>.thisPhone(): EncryptionKey? =
    firstOrNull { it.onPhone && PhoneKeys.state(it) == PhoneKeyState.WORKS }

/**
 * Runs [action] with the user's encryption keys opened by this phone's key, a fingerprint or face
 * check, when it works here; otherwise, or when the user turns from the check to a security key,
 * by the security key they plug in or hold up, which [ring] finds.
 */
internal suspend fun <T> withOpener(ring: KeyRing, keys: List<EncryptionKey>, action: suspend (VaultOpener) -> T): T {
    val phone = keys.thisPhone()
    val securityKeys = keys.onSecurityKeys()
    if (phone != null) {
        try {
            return action(VaultOpener.Key(phone.id))
        } catch (e: CoreException.Cancelled) {
            if (securityKeys.isEmpty()) throw e
        } catch (e: CoreException.Failed) {
            if (e.code != PHONE_KEY_GONE || securityKeys.isEmpty()) throw e
        }
    }
    val which = withContext(Dispatchers.IO) { ring.which() }
    return action(VaultOpener.Key(which.id))
}

/** The user's encryption keys on security keys, which a security key is looked for among. */
internal fun List<EncryptionKey>.onSecurityKeys(): List<EncryptionKey> = filterNot { it.onPhone }
