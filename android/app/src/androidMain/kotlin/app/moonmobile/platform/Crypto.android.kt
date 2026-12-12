package app.moonmobile.platform

import android.content.pm.PackageManager
import android.hardware.fingerprint.FingerprintManager
import android.os.SystemClock
import androidx.biometric.BiometricManager
import java.security.SecureRandom
import javax.crypto.SecretKeyFactory
import javax.crypto.spec.PBEKeySpec

actual object Crypto {
    actual fun pbkdf2Sha256(password: String, salt: ByteArray, iterations: Int, bytes: Int): ByteArray {
        val spec = PBEKeySpec(password.toCharArray(), salt, iterations, bytes * 8)
        return SecretKeyFactory.getInstance("PBKDF2WithHmacSHA256").generateSecret(spec).encoded
    }

    actual fun randomBytes(count: Int): ByteArray = ByteArray(count).also { SecureRandom().nextBytes(it) }

    actual fun elapsedMs(): Long = SystemClock.elapsedRealtime()

    actual fun biometricsAvailable(context: PlatformContext, strong: Boolean): Boolean {
        val kind = if (strong) BiometricManager.Authenticators.BIOMETRIC_STRONG else BiometricManager.Authenticators.BIOMETRIC_WEAK
        return BiometricManager.from(context).canAuthenticate(kind) == BiometricManager.BIOMETRIC_SUCCESS
    }

    /**
     * Android says only whether SOME reliable (class 3) biometric is enrolled, so the kinds are
     * worked out, each erring towards "the prompt may take it" — that is the side on which a
     * kind the user switched off stays shut:
     *  - a fingerprint, when one is enrolled (or, if the phone will not say, when it has the
     *    sensor);
     *  - a face, when no fingerprint is enrolled — then the reliable biometric there is can only
     *    be the face — or when the phone has a face or iris sensor Android knows of. Whether such
     *    a sensor is the reliable kind cannot be asked while a fingerprint is enrolled too.
     *
     * `FingerprintManager` is deprecated and still the one way to ask about the fingerprint
     * alone: its replacement, `BiometricManager`, answers for every kind together.
     */
    @Suppress("DEPRECATION")
    actual fun biometricKinds(context: PlatformContext): BioKinds {
        if (!biometricsAvailable(context, strong = true)) return BioKinds(finger = false, face = false)
        val packages = context.packageManager
        val finger = try {
            val manager = context.getSystemService(FingerprintManager::class.java)
            manager != null && manager.isHardwareDetected && manager.hasEnrolledFingerprints()
        } catch (e: Exception) {
            packages.hasSystemFeature(PackageManager.FEATURE_FINGERPRINT)
        }
        val faceSensor = packages.hasSystemFeature(PackageManager.FEATURE_FACE) ||
            packages.hasSystemFeature(PackageManager.FEATURE_IRIS)
        return BioKinds(finger = finger, face = !finger || faceSensor)
    }
}
