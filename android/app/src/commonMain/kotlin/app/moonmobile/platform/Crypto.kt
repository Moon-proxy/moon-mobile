package app.moonmobile.platform

/** What the app lock needs from the platform: key derivation, randomness, a clock and biometrics. */
expect object Crypto {
    /** PBKDF2 with HMAC-SHA256: [bytes] bytes derived from [password] and [salt]. */
    fun pbkdf2Sha256(password: String, salt: ByteArray, iterations: Int, bytes: Int): ByteArray

    fun randomBytes(count: Int): ByteArray

    /** Milliseconds of a clock that keeps running while the phone sleeps and is never set back. */
    fun elapsedMs(): Long

    /** Whether the phone can use biometrics of this kind and has one enrolled. */
    fun biometricsAvailable(context: PlatformContext, strong: Boolean): Boolean

    /** What the phone's own biometric prompt may open the app with ([BioKinds]). */
    fun biometricKinds(context: PlatformContext): BioKinds
}

/**
 * What the phone's own prompt for reliable biometrics may accept. The prompt chooses between
 * them itself: an app can neither ask for one kind alone nor learn which one answered.
 */
data class BioKinds(
    /** A fingerprint. */
    val finger: Boolean,
    /** A face (or an iris) of the reliable kind: read by a 3D sensor, not the plain camera. */
    val face: Boolean,
) {
    val any: Boolean get() = finger || face
}
