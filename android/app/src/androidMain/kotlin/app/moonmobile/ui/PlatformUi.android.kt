package app.moonmobile.ui

import android.Manifest
import android.app.Activity
import android.content.Context
import android.content.ContextWrapper
import android.content.Intent
import android.content.pm.ActivityInfo
import android.graphics.Bitmap
import android.net.Uri
import android.os.Build
import kotlinx.coroutines.delay
import androidx.compose.runtime.setValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.LaunchedEffect
import android.os.SystemClock
import android.hardware.SensorManager
import android.hardware.SensorEventListener
import android.hardware.SensorEvent
import android.hardware.Sensor
import android.provider.DocumentsContract
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.biometric.BiometricManager
import androidx.biometric.BiometricPrompt
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.material3.Button
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.painter.Painter
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.unit.dp
import androidx.core.content.ContextCompat
import androidx.core.content.FileProvider
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import androidx.fragment.app.FragmentActivity
import app.moonmobile.R
import app.moonmobile.core.AppLock
import app.moonmobile.core.Native
import app.moonmobile.core.Updater
import app.moonmobile.platform.PickedFile
import app.moonmobile.platform.PlatformContext
import app.moonmobile.platform.picked
import java.io.File
import java.nio.ByteBuffer
import kotlinx.coroutines.launch
import app.moonmobile.text.tr

@Composable
actual fun platformContext(): PlatformContext = LocalContext.current

@Composable
actual fun BackHandler(enabled: Boolean, onBack: () -> Unit) =
    androidx.activity.compose.BackHandler(enabled = enabled, onBack = onBack)

@Composable
actual fun imagePainter(name: String): Painter = painterResource(
    when (name) {
        "ex_binance" -> R.drawable.ex_binance
        "ex_bybit" -> R.drawable.ex_bybit
        "ex_okx" -> R.drawable.ex_okx
        "ex_gate" -> R.drawable.ex_gate
        "ex_bitget" -> R.drawable.ex_bitget
        "ex_htx" -> R.drawable.ex_htx
        "ex_hyperliquid" -> R.drawable.ex_hyperliquid
        "lock_emblem" -> R.drawable.lock_emblem
        "lock_wordmark" -> R.drawable.lock_wordmark
        else -> R.drawable.logo_large
    },
)

@Composable
actual fun SystemBarsEffect(dark: Boolean) {
    val view = LocalView.current
    if (!view.isInEditMode) {
        SideEffect {
            val window = (view.context as? Activity)?.window ?: return@SideEffect
            val bars = WindowCompat.getInsetsController(window, view)
            bars.isAppearanceLightStatusBars = !dark
            bars.isAppearanceLightNavigationBars = !dark
        }
    }
}

@Composable
actual fun LandscapeWhileShown() {
    val activity = LocalContext.current.findActivity()
    DisposableEffect(activity) {
        val window = activity?.window
        val before = activity?.requestedOrientation ?: ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED
        activity?.requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE
        val bars = if (window != null) WindowCompat.getInsetsController(window, window.decorView) else null
        bars?.systemBarsBehavior = WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
        bars?.hide(WindowInsetsCompat.Type.systemBars())
        onDispose {
            bars?.show(WindowInsetsCompat.Type.systemBars())
            activity?.requestedOrientation = before
        }
    }
}

/**
 * The report turns with the phone even when the phone's auto-rotate is off; leaving it hands the
 * screen back to the phone's own setting.
 */
@Composable
actual fun AnyOrientationWhileShown() {
    val activity = LocalContext.current.findActivity()
    DisposableEffect(activity) {
        val before = activity?.requestedOrientation ?: ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED
        activity?.requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_SENSOR
        onDispose { activity?.requestedOrientation = before }
    }
}

/** A tablet or an open Fold shows the phone's layout scaled up to its width (drawn for 420 dp). */
actual fun autoUiScale(smallestWidthDp: Float): Float = (smallestWidthDp / 420f).coerceIn(1f, 2.2f)

/** Android's dialogs and menus are windows of their own and take the app's scale as they are. */
actual val popupsAtBaseDensity: Boolean = false

private fun Context.findActivity(): Activity? {
    var context: Context = this
    while (context is ContextWrapper) {
        if (context is Activity) return context
        context = context.baseContext
    }
    return null
}

@Composable
actual fun smallestScreenWidthDp(): Float = LocalConfiguration.current.smallestScreenWidthDp.toFloat()

@Composable
actual fun rememberDocumentPicker(onPicked: (PickedFile?) -> Unit): Launcher<Array<String>> {
    val launcher = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        onPicked(uri?.picked())
    }
    return Launcher { types -> launcher.launch(types) }
}

@Composable
actual fun rememberFolderPicker(onPicked: (PickedFolder?) -> Unit): Launcher<Unit?> {
    val launcher = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocumentTree()) { uri ->
        onPicked(uri?.let { AndroidFolder(it) })
    }
    return Launcher { launcher.launch(null) }
}

@Composable
actual fun rememberNotificationPermission(onResult: () -> Unit): Launcher<Unit?> {
    val launcher = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { onResult() }
    return Launcher {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            launcher.launch(Manifest.permission.POST_NOTIFICATIONS)
        } else {
            onResult()
        }
    }
}

@Composable
actual fun rememberSaveAs(mime: String, onPicked: (SaveTarget?) -> Unit): Launcher<String> {
    val launcher = rememberLauncherForActivityResult(ActivityResultContracts.CreateDocument(mime)) { uri ->
        onPicked(uri?.let { AndroidSaveTarget(it) })
    }
    return Launcher { name -> launcher.launch(name) }
}

actual abstract class PickedFolder {
    abstract val uri: Uri
}

private class AndroidFolder(override val uri: Uri) : PickedFolder()

actual abstract class SaveTarget {
    abstract val uri: Uri
}

private class AndroidSaveTarget(override val uri: Uri) : SaveTarget()

actual fun writeIntoFolder(context: PlatformContext, folder: PickedFolder, name: String, bytes: ByteArray, mime: String): String? = try {
    val resolver = context.contentResolver
    val tree = folder.uri
    val parent = DocumentsContract.buildDocumentUriUsingTree(tree, DocumentsContract.getTreeDocumentId(tree))
    val target = DocumentsContract.createDocument(resolver, parent, mime, name)
        ?: throw IllegalStateException(tr("не удалось создать {0} в выбранной папке", name))
    resolver.openOutputStream(target)?.use { it.write(bytes) } ?: throw IllegalStateException(tr("не удалось записать {0}", name))
    null
} catch (e: Exception) {
    tr("Не удалось сохранить: {0}", e.message)
}

actual fun copyToTarget(context: PlatformContext, target: SaveTarget, path: String): String? = try {
    context.contentResolver.openOutputStream(target.uri)?.use { out -> File(path).inputStream().use { it.copyTo(out) } }
        ?: throw IllegalStateException(tr("файл не открылся"))
    null
} catch (e: Exception) {
    tr("Не удалось сохранить: {0}", e.message)
}

actual fun shareFiles(context: PlatformContext, paths: List<String>, mime: String, title: String): String? = try {
    val authority = "${context.packageName}.files"
    val uris = ArrayList(paths.map { FileProvider.getUriForFile(context, authority, File(it)) })
    val send = if (uris.size == 1) {
        Intent(Intent.ACTION_SEND).setType(mime).putExtra(Intent.EXTRA_STREAM, uris[0])
    } else {
        Intent(Intent.ACTION_SEND_MULTIPLE).setType(mime).putParcelableArrayListExtra(Intent.EXTRA_STREAM, uris)
    }.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
    context.startActivity(Intent.createChooser(send, title).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
    null
} catch (e: Exception) {
    tr("Не удалось отправить: {0}", e.message)
}

actual fun readFileBytes(path: String): ByteArray = File(path).readBytes()

actual fun writeFileText(path: String, text: String) {
    File(path).apply { parentFile?.mkdirs() }.writeText(text)
}

actual fun writeFileBytes(path: String, bytes: ByteArray) {
    File(path).apply { parentFile?.mkdirs() }.writeBytes(bytes)
}

actual fun readAssetText(context: PlatformContext, name: String): String =
    context.assets.open(name).bufferedReader().use { it.readText() }

actual fun extractAsset(context: PlatformContext, name: String, target: String): Boolean =
    try {
        val file = File(target).apply { parentFile?.mkdirs() }
        context.assets.open(name).use { input -> file.outputStream().use { input.copyTo(it) } }
        true
    } catch (e: java.io.IOException) {
        false
    }

actual class ChartFrame actual constructor(width: Int, height: Int) {
    // The bridge draws into this memory directly; the bitmap is what the screen shows.
    private val buffer = ByteBuffer.allocateDirect(width * height * 4)
    private val bitmap = Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888)
    actual val image: ImageBitmap = bitmap.asImageBitmap()

    actual fun draw(request: String): String {
        val reply = Native.chart(request, buffer)
        buffer.rewind()
        bitmap.copyPixelsFromBuffer(buffer)
        return reply
    }

    /** Android's bitmap takes the pixels as they are drawn. */
    actual fun publish() {}
}

@Composable
actual fun pendingUpdateVersion(): String? {
    val update by Updater.update.collectAsState()
    return update?.version
}

@Composable
actual fun UpdateSettingsBody(onInstall: () -> Unit) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val update by Updater.update.collectAsState()
    val stage by Updater.stage.collectAsState()
    val next = update
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Text(
            when {
                !Updater.configured ->
                    tr("Обновление по воздуху выключено в этой сборке: она подписана не ключом выпусков.")
                next != null -> tr("Доступна v{0}.", next.version)
                stage is Updater.Stage.Checking -> tr("Проверяю…")
                stage is Updater.Stage.Failed -> (stage as Updater.Stage.Failed).text
                stage is Updater.Stage.UpToDate -> tr("Установлена последняя версия.")
                else -> tr("Приложение проверяет обновления при запуске, при возвращении в него (не чаще раза в 10 минут) и каждый час.")
            },
            style = MaterialTheme.typography.bodySmall,
            color = Palette.textDim,
        )
        if (Updater.configured) {
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                if (next != null) {
                    Button(onClick = onInstall) { Text(tr("Установить v{0}", next.version)) }
                }
                OutlinedButton(onClick = { scope.launch { Updater.check(context) } }) {
                    Text(tr("Проверить"))
                }
            }
        }
    }
}

@Composable
actual fun canAskBiometrics(): Boolean = LocalContext.current.findActivity() is FragmentActivity

/** An Android phone may get a fingerprint or a reliable face later: the box stays, with why. */
actual fun biometricAbsentHint(context: PlatformContext, face: Boolean): String? =
    if (face) {
        tr("На этом телефоне недоступно. Android даёт приложениям только надёжное распознавание лица (3D-датчик): лицо через обычную камеру можно обмануть фотографией.")
    } else {
        tr("На телефоне нет сохранённого отпечатка: добавьте его в настройках Android.")
    }

actual fun askBiometrics(context: PlatformContext, onOk: () -> Unit) {
    val activity = context.findActivity() as? FragmentActivity ?: return
    // The prompt takes whichever reliable biometric the phone has, so it is shown only when all
    // it may take is switched on: asked again here, at the moment of showing it.
    val opens = AppLock.opensWith(context)
    if (!opens.any) return
    // Only Class 3 biometrics: a face seen by the plain front camera (Class 2) can be fooled by a
    // photo, so Android is not allowed to offer it.
    val authenticators = BiometricManager.Authenticators.BIOMETRIC_STRONG
    val prompt = BiometricPrompt(
        activity,
        ContextCompat.getMainExecutor(activity),
        object : BiometricPrompt.AuthenticationCallback() {
            override fun onAuthenticationSucceeded(result: BiometricPrompt.AuthenticationResult) {
                // A prompt left open while the settings changed opens nothing.
                if (AppLock.opensWith(context).any) onOk()
            }
        },
    )
    val info = BiometricPrompt.PromptInfo.Builder()
        .setTitle(tr("Вход в MoonMobile"))
        .setSubtitle(
            when {
                opens.finger && opens.face -> tr("Отпечаток или лицо")
                opens.face -> tr("Распознавание лица")
                else -> tr("Отпечаток пальца")
            },
        )
        .setNegativeButtonText(tr("Пароль"))
        .setAllowedAuthenticators(authenticators)
        .build()
    try {
        prompt.authenticate(info)
    } catch (e: Exception) {
        // The phone refused the prompt: the password stays the way in.
    }
}

actual fun closeScreen(context: PlatformContext) {
    context.findActivity()?.finish()
}

/** Below this many lux a light room counts as dark, above [AMBIENT_LIGHT] a dark one as light. */
private const val AMBIENT_DARK = 15f
private const val AMBIENT_LIGHT = 60f

/** The first reading decides against the middle of the two. */
private const val AMBIENT_MIDDLE = 35f

/** How long a change of light must last before the theme follows it. */
private const val AMBIENT_HOLD_MS = 4_000L

@Composable
actual fun rememberAmbientDark(): Boolean? {
    val context = LocalContext.current
    var lux by remember { mutableStateOf<Float?>(null) }
    var dark by remember { mutableStateOf<Boolean?>(null) }
    DisposableEffect(context) {
        val manager = context.getSystemService(Context.SENSOR_SERVICE) as? SensorManager
        val sensor = manager?.getDefaultSensor(Sensor.TYPE_LIGHT)
        if (manager == null || sensor == null) {
            onDispose {}
        } else {
            val listener = object : SensorEventListener {
                override fun onSensorChanged(event: SensorEvent) {
                    event.values.firstOrNull()?.let { lux = it }
                }

                override fun onAccuracyChanged(sensor: Sensor?, accuracy: Int) {}
            }
            manager.registerListener(listener, sensor, SensorManager.SENSOR_DELAY_NORMAL)
            onDispose { manager.unregisterListener(listener) }
        }
    }
    // The sensor reports only when the light changes: the hold is timed here, not by its events.
    LaunchedEffect(Unit) {
        var since = 0L
        while (true) {
            val now = lux
            val current = dark
            if (now != null) {
                if (current == null) {
                    dark = now < AMBIENT_MIDDLE
                } else {
                    val turn = if (current) now > AMBIENT_LIGHT else now < AMBIENT_DARK
                    val clock = SystemClock.elapsedRealtime()
                    when {
                        !turn -> since = 0L
                        since == 0L -> since = clock
                        clock - since >= AMBIENT_HOLD_MS -> {
                            dark = !current
                            since = 0L
                        }
                    }
                }
            }
            delay(500)
        }
    }
    return dark
}

actual val ambientNote: String get() =
    tr("Тёмная в темноте, светлая при ярком свете: решает датчик освещённости телефона. Меняется, когда новый свет держится несколько секунд. Пока датчик не ответил — как в системе.")
