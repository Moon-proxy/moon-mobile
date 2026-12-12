package app.moonmobile.core

import app.moonmobile.platform.BioKinds
import app.moonmobile.platform.Crypto
import app.moonmobile.platform.PlatformContext as Context
import app.moonmobile.platform.prefsOf
import app.moonmobile.platform.sameSecret
import app.moonmobile.text.nowMs
import kotlin.concurrent.Volatile
import kotlin.io.encoding.Base64
import kotlin.io.encoding.ExperimentalEncodingApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

/**
 * The app's own lock: a password, and with it — never without it — the phone's fingerprint or
 * face. The connections keep running behind a locked screen; only the screen is locked.
 */
@OptIn(ExperimentalEncodingApi::class)
object AppLock {
    private const val FILE = "moonmobile_lock"
    private const val ITERATIONS = 60_000
    /** For a new password; one set earlier with fewer characters still opens the app. */
    const val MIN_PASSWORD = 6

    /** Wrong passwords in a row that cost nothing; past them each try waits, the wait doubling. */
    private const val FREE_TRIES = 5
    private const val FIRST_WAIT_MS = 30_000L
    private const val MAX_WAIT_MS = 30 * 60_000L

    data class Settings(
        val passwordSet: Boolean = false,
        val finger: Boolean = false,
        val face: Boolean = false,
        /** Locks again when the app comes back after this many seconds away; 0 locks every time. */
        val afterSec: Int = 60,
    )

    private val settingsFlow = MutableStateFlow(Settings())
    val settings: StateFlow<Settings> = settingsFlow.asStateFlow()

    private val lockedFlow = MutableStateFlow(false)
    val locked: StateFlow<Boolean> = lockedFlow.asStateFlow()

    @Volatile
    private var loaded = false
    private var awayAt = 0L

    private fun prefs(context: Context) = prefsOf(context, FILE)

    /** Reads the settings once per process; a process that starts with a password starts locked. */
    fun load(context: Context) {
        if (loaded) return
        loaded = true
        val p = prefs(context)
        val set = p.getString("hash", null) != null
        settingsFlow.value = Settings(
            passwordSet = set,
            finger = set && p.getBoolean("finger", false),
            face = set && p.getBoolean("face", false),
            afterSec = p.getInt("after", 60),
        )
        lockedFlow.value = set
    }

    private fun hash(password: String, salt: ByteArray): ByteArray =
        Crypto.pbkdf2Sha256(password, salt, ITERATIONS, 32)

    /** Sets or changes the password; null removes it, and the fingerprint and face with it. */
    fun setPassword(context: Context, password: String?) {
        val p = prefs(context)
        if (password == null) {
            p.edit().remove("hash").remove("salt").remove("fails").remove("wait_until")
                .putBoolean("finger", false).putBoolean("face", false).apply()
            settingsFlow.value = settingsFlow.value.copy(passwordSet = false, finger = false, face = false)
            lockedFlow.value = false
            return
        }
        val salt = Crypto.randomBytes(16)
        p.edit()
            .putString("salt", Base64.Default.encode(salt))
            .putString("hash", Base64.Default.encode(hash(password, salt)))
            .apply()
        settingsFlow.value = settingsFlow.value.copy(passwordSet = true)
    }

    /**
     * How long until the next password may be tried, in ms; 0 now. Counted on the wall clock and
     * kept in the settings, so neither closing the app nor a restart clears it; never more than
     * [MAX_WAIT_MS] ahead, so a clock set back cannot lock the owner out for long.
     */
    fun waitMs(context: Context): Long =
        (prefs(context).getLong("wait_until", 0L) - nowMs()).coerceIn(0L, MAX_WAIT_MS)

    /**
     * Tries a password with [check] unless a wait is on, and counts the miss: the app's own
     * password and the servers.enc one that takes it away share the count. False while waiting.
     */
    fun attempt(context: Context, check: () -> Boolean): Boolean {
        if (waitMs(context) > 0L) return false
        val p = prefs(context)
        if (check()) {
            p.edit().remove("fails").remove("wait_until").apply()
            return true
        }
        val fails = p.getInt("fails", 0) + 1
        val edit = p.edit().putInt("fails", fails)
        if (fails >= FREE_TRIES) {
            val shift = (fails - FREE_TRIES).coerceAtMost(10)
            val wait = (FIRST_WAIT_MS shl shift).coerceAtMost(MAX_WAIT_MS)
            edit.putLong("wait_until", nowMs() + wait)
        }
        edit.apply()
        return false
    }

    /**
     * The owner's finger or face opened the app: the wrong passwords before it were not his, or
     * no longer matter, so their count and any wait are cleared.
     */
    fun unlockByBiometrics(context: Context) {
        prefs(context).edit().remove("fails").remove("wait_until").apply()
        unlock()
    }

    /** Whether [password] is the app's password. Slow on purpose: call it off the UI thread. */
    fun verify(context: Context, password: String): Boolean = attempt(context) {
        val p = prefs(context)
        val stored = p.getString("hash", null) ?: return@attempt false
        val salt = Base64.Default.decode(p.getString("salt", "") ?: "")
        val computed = hash(password, salt)
        sameSecret(Base64.Default.decode(stored), computed)
    }

    /** Fingerprint and face are allowed only with a password set. */
    fun setBiometrics(context: Context, finger: Boolean, face: Boolean) {
        val set = settingsFlow.value.passwordSet
        val f = set && finger
        val fc = set && face
        prefs(context).edit().putBoolean("finger", f).putBoolean("face", fc).apply()
        settingsFlow.value = settingsFlow.value.copy(finger = f, face = fc)
    }

    fun setAfter(context: Context, seconds: Int) {
        prefs(context).edit().putInt("after", seconds).apply()
        settingsFlow.value = settingsFlow.value.copy(afterSec = seconds)
    }

    fun unlock() {
        lockedFlow.value = false
    }

    /**
     * The app's window opened anew — launched from the icon after it was swiped away or closed
     * with Back — rather than turned or returned to: always locked, however short the absence.
     * The process outlives the window (the connection service keeps it), so only this tells a
     * fresh launch apart.
     */
    fun onLaunch() {
        if (settingsFlow.value.passwordSet) lockedFlow.value = true
    }

    /** The app left the screen. */
    fun onAway() {
        awayAt = Crypto.elapsedMs()
    }

    /**
     * The app came back: locks when it was away long enough. The absence counts once: iOS makes
     * the app active again after its own Face ID sheet too, and a second look at the same absence
     * would lock it again right after the face unlocked it, over and over.
     */
    fun onBack() {
        val s = settingsFlow.value
        val away = awayAt
        awayAt = 0L
        if (!s.passwordSet || away == 0L) return
        if (Crypto.elapsedMs() - away >= s.afterSec * 1000L) lockedFlow.value = true
    }

    /** What the phone's own prompt may open the app with. */
    fun kinds(context: Context): BioKinds = Crypto.biometricKinds(context)

    /**
     * Which of the fingerprint and the face open the app: nothing, unless every kind the phone's
     * prompt may accept is switched on.
     *
     * The phone's prompt chooses between the fingerprint and the face itself. An app can neither
     * ask it for one of them nor learn which one answered, so a kind switched off here can only
     * be kept out by not showing the prompt at all. Showing it because the face is on, on a
     * phone that takes a fingerprint, let a fingerprint that was switched off open the app.
     */
    fun opensWith(settings: Settings, kinds: BioKinds): BioKinds {
        val none = BioKinds(finger = false, face = false)
        if (!settings.passwordSet) return none
        val finger = settings.finger && kinds.finger
        val face = settings.face && kinds.face
        val refused = (kinds.finger && !finger) || (kinds.face && !face)
        return if (refused) none else BioKinds(finger, face)
    }

    fun opensWith(context: Context): BioKinds = opensWith(settingsFlow.value, kinds(context))
}
