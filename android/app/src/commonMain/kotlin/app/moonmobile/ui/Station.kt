package app.moonmobile.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.Button
import androidx.compose.material3.Checkbox
import androidx.compose.material3.CheckboxDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import app.moonmobile.core.AppState
import app.moonmobile.core.Reply
import app.moonmobile.core.Session
import app.moonmobile.core.Snapshot
import app.moonmobile.core.StationClient
import app.moonmobile.core.StationClient.Address
import app.moonmobile.json.JSONArray
import app.moonmobile.json.JSONObject
import app.moonmobile.platform.Platform
import androidx.compose.runtime.collectAsState
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import app.moonmobile.text.trIn
import app.moonmobile.text.tr

/*
 * Settings → Станция: a station on the user's Linux server, set up from the phone the way
 * MoonTerminal sets it up (its own code in the bridge), and its upkeep: cores, the Telegram bot,
 * the trade tape, updates. Every server step is a job the bridge runs; its lines show below.
 */

/** The job running, or the last one: what it said and how it ended. */
private class StationJob {
    var running by mutableStateOf(false)
    var lines by mutableStateOf<List<String>>(emptyList())
    var error by mutableStateOf<String?>(null)
    var done by mutableStateOf<String?>(null)
}

/** Starts a job with [start] and follows it to its end: its result, or null with the error shown. */
private suspend fun follow(job: StationJob, done: String? = null, start: suspend () -> Reply): JSONObject? {
    job.running = true
    job.error = null
    job.done = null
    job.lines = emptyList()
    val started = start()
    if (!started.ok) {
        job.running = false
        job.error = started.message
        return null
    }
    while (true) {
        delay(500L)
        val state = StationClient.job()
        // The station's steps are the bridge's words, Russian: in the app's language.
        job.lines = state.optJSONArray("lines")?.strings().orEmpty().map { trIn(it) }
        if (!state.optBoolean("running", false)) {
            job.running = false
            if (state.has("error")) {
                job.error = trIn(state.optString("error"))
                return null
            }
            job.done = done
            return state.optJSONObject("result") ?: JSONObject()
        }
    }
}

private fun JSONArray.strings(): List<String> = (0 until length()).map { optString(it) }

@Composable
internal fun StationPanel(snapshot: Snapshot?) {
    val context = platformContext()
    val job = remember { StationJob() }
    val appState by Session.state.collectAsState()
    var saved by remember { mutableStateOf(StationClient.saved(context)) }
    var keyError by remember { mutableStateOf<String?>(null) }
    LaunchedEffect(snapshot != null) {
        if (snapshot != null) keyError = StationClient.ensureKey(context)
    }
    Column(verticalArrangement = Arrangement.spacedBy(8.dp), modifier = Modifier.fillMaxWidth()) {
        val address = saved
        when {
            snapshot == null -> Hint(tr("Сначала подключитесь к ядрам: станция получает их ключи из этого телефона."))
            address == null -> {
                TerminalImport(job) { adopted ->
                    StationClient.save(context, adopted)
                    saved = adopted
                }
                HorizontalDivider()
                SubTitle(tr("Новая станция"))
                InstallWizard(snapshot, job) { installed ->
                    StationClient.save(context, installed)
                    saved = installed
                }
            }
            else -> StationView(address, snapshot, appState.viaStation, job) {
                StationClient.save(context, null)
                saved = null
            }
        }
        keyError?.let { Problem(it) }
        JobLog(job)
    }
}

/**
 * «Через станцию» before any connection: connect through the station this phone knows, put the
 * gateway on it when it is missing or old, or take over a station MoonTerminal set up.
 */
@Composable
internal fun StationConnect(state: AppState, onConnect: () -> Unit) {
    val context = platformContext()
    val scope = rememberCoroutineScope()
    val job = remember { StationJob() }
    var saved by remember { mutableStateOf(StationClient.saved(context)) }
    var keyError by remember { mutableStateOf<String?>(null) }
    LaunchedEffect(Unit) { keyError = StationClient.ensureKey(context) }
    Column(verticalArrangement = Arrangement.spacedBy(8.dp), modifier = Modifier.fillMaxWidth()) {
        val address = saved
        if (address == null) {
            Hint(
                tr("Станция ещё не настроена на этом телефоне. Перенесите её из MoonTerminal ниже — или установите новую: подключитесь к ядрам напрямую и откройте Настройки → Станция."),
            )
            TerminalImport(job) { adopted ->
                StationClient.save(context, adopted)
                saved = adopted
            }
        } else {
            Hint(tr("Станция {0}", address.text))
            Action(tr("Подключиться через станцию"), Act.Main, enabled = !job.running) {
                onConnect()
                Session.autoConnect = true
                Session.connectStation(context)
            }
            val code = state.stationCode
            if (code == "no_gateway" || code == "gateway_down" || code == "gateway_old") {
                Action(
                    if (code == "no_gateway") tr("Установить шлюз на станцию") else tr("Обновить шлюз на станции"),
                    enabled = !job.running,
                ) {
                    scope.launch {
                        if (installGateway(context, job, address)) {
                            onConnect()
                            Session.autoConnect = true
                            Session.connectStation(context)
                        }
                    }
                }
                GatewayHint()
            }
            Action(tr("Забыть эту станцию"), Act.Quiet, enabled = !job.running) {
                StationClient.save(context, null)
                saved = null
            }
        }
        keyError?.let { Problem(it) }
        JobLog(job)
    }
}

@Composable
private fun GatewayHint() {
    Hint(
        tr("Шлюз — вторая служба рядом со станцией на вашем сервере: на ключах, которые уже хранит станция, он держит подключения к ядрам, а телефон заходит к нему по SSH станции. Новых портов и паролей нет."),
    )
}

/** Put the gateway the app carries on the station; whether it went through (the job says why not). */
private suspend fun installGateway(context: app.moonmobile.platform.PlatformContext, job: StationJob, address: Address): Boolean {
    val path = Platform.cacheRoot(context) + "/moonmobile-gateway"
    val copied = withContext(Dispatchers.Default) { extractAsset(context, "gateway/moonmobile-gateway-x86_64", path) }
    if (!copied) {
        job.error = tr("В этой сборке приложения нет шлюза для станции.")
        return false
    }
    return follow(job, tr("Шлюз установлен на станцию.")) {
        StationClient.start("station_gateway", address) { put("binary", path) }
    } != null
}

/**
 * Take over the station MoonTerminal set up: its address and host key from the terminal's
 * `remote/hosts.toml` (or the address alone, the key read from the server), this phone's key
 * added on the server by one command, then a login that proves both.
 */
@Composable
private fun TerminalImport(job: StationJob, onAdopted: (Address) -> Unit) {
    val context = platformContext()
    val scope = rememberCoroutineScope()
    val clipboard = androidx.compose.ui.platform.LocalClipboardManager.current
    var addressText by remember { mutableStateOf("") }
    var fingerprint by remember { mutableStateOf("") }
    var admin by remember { mutableStateOf("moon") }
    var fromFile by remember { mutableStateOf(false) }
    var public by remember { mutableStateOf<String?>(null) }
    val pickHosts = rememberDocumentPicker { file ->
        if (file != null) {
            scope.launch {
                val temp = Platform.cacheRoot(context) + "/terminal_hosts.toml"
                val problem = Platform.importFile(context, file, temp)
                if (problem != null) {
                    job.error = problem
                    return@launch
                }
                val text = runCatching { Platform.readText(temp) }.getOrDefault("")
                val reply = Session.call(JSONObject().put("op", "station_terminal_hosts").put("text", text))
                val hosts = reply.json.optJSONArray("hosts")
                val first = hosts?.optJSONObject(0)
                if (!reply.ok || first == null) {
                    job.error = if (reply.ok) tr("В этом файле нет станции: MoonTerminal не настраивал её.") else reply.message
                    return@launch
                }
                val port = first.optInt("port", 22)
                addressText = if (port == 22) first.optString("host") else "${first.optString("host")}:$port"
                fingerprint = first.optString("fingerprint")
                admin = first.optString("admin", "moon")
                fromFile = true
                job.error = null
            }
        }
    }
    SubTitle(tr("Перенести из MoonTerminal"))
    Hint(
        tr("Если станцию уже установил MoonTerminal, настраивать её заново не нужно. Выберите файл hosts.toml из папки MoonTerminal на компьютере (подпапка remote) — в нём только адрес станции и отпечаток её ключа, паролей и ключей там нет. Или впишите адрес станции."),
    )
    Action(tr("Выбрать файл hosts.toml"), enabled = !job.running) { pickHosts.launch(arrayOf("*/*")) }
    OutlinedTextField(
        value = addressText,
        onValueChange = {
            addressText = it
            fromFile = false
            fingerprint = ""
        },
        label = { Text(tr("IP станции (или IP:порт)")) },
        singleLine = true,
        enabled = !job.running,
        modifier = Modifier.fillMaxWidth(),
    )
    val address = StationClient.parseAddress(addressText) ?: return
    if (fingerprint.isEmpty()) {
        Action(tr("Проверить сервер"), Act.Main, enabled = !job.running) {
            scope.launch {
                follow(job) { StationClient.start("station_probe", address) }
                    ?.optString("fingerprint")?.takeIf { it.isNotEmpty() }?.let { fingerprint = it }
            }
        }
        return
    }
    Text(tr("Отпечаток ключа сервера:"), style = MaterialTheme.typography.bodyMedium)
    Text(fingerprint, fontFamily = FontFamily.Monospace, style = MaterialTheme.typography.bodySmall)
    if (!fromFile) {
        Hint(tr("Сверьте его с отпечатком станции в MoonTerminal или в консоли провайдера."))
    }
    LaunchedEffect(Unit) { public = StationClient.publicKey(context) }
    val key = public
    if (key == null) {
        Hint(tr("Готовлю ключ телефона…"))
        return
    }
    // The administrator's name goes into a command for the server: a login name or no command.
    if (!LOGIN_NAME.matches(admin)) {
        Hint(tr("Имя администратора «{0}» не похоже на имя пользователя Linux — проверьте его.", admin))
        return
    }
    val command = "echo '$key' | sudo tee -a /home/$admin/.ssh/authorized_keys"
    Hint(
        tr("Добавьте ключ этого телефона на сервер: выполните одну команду в консоли провайдера (вход root) или в SSH-терминале под администратором {0}. Пароли при этом не меняются.", admin),
    )
    Text(command, fontFamily = FontFamily.Monospace, style = MaterialTheme.typography.bodySmall)
    Action(tr("Скопировать команду")) { clipboard.setText(androidx.compose.ui.text.AnnotatedString(command)) }
    Action(tr("Проверить и перенести"), Act.Main, enabled = !job.running) {
        scope.launch {
            val done = follow(job, tr("Станция перенесена в приложение.")) {
                StationClient.start("station_adopt", address) {
                    put("fingerprint", fingerprint)
                    put("admin", admin)
                }
            }
            if (done != null) onAdopted(address)
        }
    }
}

@Composable
private fun InstallWizard(snapshot: Snapshot, job: StationJob, onInstalled: (Address) -> Unit) {
    val context = platformContext()
    val scope = rememberCoroutineScope()
    var addressText by remember { mutableStateOf("") }
    var user by remember { mutableStateOf("root") }
    var password by remember { mutableStateOf("") }
    var byKey by remember { mutableStateOf(false) }
    var keyText by remember { mutableStateOf("") }
    var keyName by remember { mutableStateOf("") }
    var passphrase by remember { mutableStateOf("") }
    // The server's key as it presented it, confirmed by the user, and what the check found.
    var probed by remember { mutableStateOf<Pair<Address, String>?>(null) }
    var confirmed by remember { mutableStateOf(false) }
    var check by remember { mutableStateOf<JSONObject?>(null) }
    var understood by remember { mutableStateOf(false) }
    var picked by remember(snapshot.cores) {
        mutableStateOf(snapshot.cores.filter { it.enabled }.map { it.id }.toSet())
    }
    val pickKey = rememberDocumentPicker { file ->
        if (file != null) {
            val temp = Platform.cacheRoot(context) + "/station_login_key"
            val problem = Platform.importFile(context, file, temp)
            if (problem == null) {
                keyText = runCatching { Platform.readText(temp) }.getOrDefault("")
                keyName = tr("ключ выбран")
                runCatching { writeFileText(temp, "") }
            } else {
                job.error = problem
            }
        }
    }
    val login = {
        JSONObject()
            .put("user", user.trim())
            .put("password", password)
            .put("key", if (byKey) keyText else "")
            .put("passphrase", if (byKey) passphrase else "")
    }
    // Anything changed above the check starts the steps over.
    val reset = {
        probed = null
        confirmed = false
        check = null
        understood = false
    }

    Hint(
        tr("Станция работает на вашем Linux-сервере круглосуточно: Telegram-бот, отчёты и лента сделок — даже когда телефон выключен. Ставится так же, как из MoonTerminal: служба из последнего релиза MoonTerminal (с проверкой SHA-256). Нужен Debian или Ubuntu с systemd 250+; лучше отдельный сервер только под станцию."),
    )
    OutlinedTextField(
        value = addressText,
        onValueChange = {
            addressText = it
            reset()
        },
        label = { Text(tr("IP сервера (или IP:порт)")) },
        singleLine = true,
        enabled = !job.running,
        modifier = Modifier.fillMaxWidth(),
    )
    OutlinedTextField(
        value = user,
        onValueChange = {
            user = it
            reset()
        },
        label = { Text(tr("Логин")) },
        singleLine = true,
        enabled = !job.running,
        modifier = Modifier.fillMaxWidth(),
    )
    Tick(tr("Вход по SSH-ключу"), byKey, enabled = !job.running) {
        byKey = it
        reset()
    }
    if (byKey) {
        Action(tr("Выбрать файл ключа"), enabled = !job.running) { pickKey.launch(arrayOf("*/*")) }
        Hint(if (keyName.isEmpty()) tr("Файл ключа не выбран.") else tr("Файл ключа: {0}", keyName))
        Secret(tr("Пароль ключа (если ключ зашифрован)"), passphrase, !job.running) { passphrase = it }
    }
    Secret(
        if (byKey) tr("Пароль sudo (если вход не под root)") else tr("Пароль"),
        password,
        !job.running,
    ) {
        password = it
        reset()
    }
    Hint(
        tr("Доступ от провайдера нужен один раз и нигде не сохраняется. После установки вход по паролю и вход root по SSH закрываются; на сервер заходит администратор moon по ключу этого телефона, а если вы вошли своим ключом — и по нему (так же зайдут MobaXterm и MoonTerminal)."),
    )

    val address = StationClient.parseAddress(addressText)
    val ready = address != null && user.isNotBlank() &&
        (if (byKey) keyText.isNotBlank() else password.isNotEmpty())
    val seen = probed
    if (seen == null) {
        Action(tr("Проверить сервер"), Act.Main, enabled = ready && !job.running) {
            val target = address ?: return@Action
            scope.launch {
                val result = follow(job) { StationClient.start("station_probe", target) }
                result?.optString("fingerprint")?.takeIf { it.isNotEmpty() }?.let { probed = target to it }
            }
        }
        return
    }

    Text(tr("Отпечаток ключа сервера:"), style = MaterialTheme.typography.bodyMedium)
    Text(seen.second, fontFamily = FontFamily.Monospace, style = MaterialTheme.typography.bodySmall)
    if (!confirmed) {
        Hint(tr("Если можете, сверьте его с консолью провайдера. Подтвердите — и приложение войдёт на сервер и проверит его, ничего не меняя."))
        Action(tr("Отпечаток верный"), Act.Main, enabled = !job.running) {
            confirmed = true
            scope.launch {
                check = follow(job) {
                    StationClient.start("station_check", seen.first) {
                        put("login", login())
                        put("fingerprint", seen.second)
                    }
                }
            }
        }
        Action(tr("Отмена"), Act.Quiet, enabled = !job.running, onClick = reset)
        return
    }

    val found = check ?: return
    HorizontalDivider()
    Text(tr("Что изменится на сервере"), style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.SemiBold)
    val ports = found.optJSONArray("ports")?.strings().orEmpty()
    when {
        found.optBoolean("ufw_active", false) -> Hint(tr("• Межсетевой экран уже включён: в него добавятся только правила для SSH."))
        found.optBoolean("ports_unknown", false) -> Problem(
            tr("• Не удалось перечислить используемые порты: межсетевой экран закроет все входящие порты, кроме SSH."),
        )
        ports.isNotEmpty() -> Problem(
            tr("• Межсетевой экран закроет порты, которые сейчас используются: {0}. Сервисы на них перестанут быть доступны снаружи.", ports.joinToString(", ")),
        )
        else -> Hint(tr("• Включится межсетевой экран; других открытых портов, кроме SSH, на сервере нет."))
    }
    Hint(tr("• Вход только по ключу; пароль и root по SSH закрываются."))
    Hint(tr("• Появится администратор moon и служба станции."))
    Text(tr("Ядра для станции"), style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.SemiBold)
    for (core in snapshot.cores) {
        Tick(core.name, core.id in picked, enabled = !job.running) { on ->
            picked = if (on) picked + core.id else picked - core.id
        }
    }
    Tick(tr("Понимаю: сервер будет закрыт так, как написано выше"), understood, enabled = !job.running) { understood = it }
    Action(tr("Установить станцию"), Act.Main, enabled = understood && picked.isNotEmpty() && !job.running) {
        scope.launch {
            val result = follow(job, done = tr("Станция установлена.")) {
                StationClient.start("station_install", seen.first) {
                    put("login", login())
                    put("fingerprint", seen.second)
                    put("cores", JSONArray().also { list -> snapshot.cores.filter { it.id in picked }.forEach { list.put(it.id) } })
                }
            }
            if (result != null) {
                password = ""
                passphrase = ""
                keyText = ""
                onInstalled(seen.first)
            }
        }
    }
}

@Composable
private fun StationView(address: Address, snapshot: Snapshot, viaStation: Boolean, job: StationJob, onGone: () -> Unit) {
    val context = platformContext()
    val scope = rememberCoroutineScope()
    var status by remember { mutableStateOf<JSONObject?>(null) }
    var token by remember { mutableStateOf("") }
    var margin by remember { mutableStateOf("") }
    var longMin by remember { mutableStateOf("") }
    var sending by remember { mutableStateOf(false) }
    var confirm by remember { mutableStateOf<String?>(null) }
    val refresh: () -> Unit = {
        scope.launch {
            follow(job) { StationClient.start("station_status", address) }?.let { read ->
                status = read
                read.optJSONObject("tape")?.let { tape ->
                    margin = tape.optInt("margin_s", 0).toString()
                    longMin = tape.optInt("long_position_min", 0).toString()
                }
            }
        }
    }
    LaunchedEffect(address) { refresh() }
    // One step then a fresh status, so the screen shows what the step did.
    val step: (String, String?, JSONObject.() -> Unit) -> Unit = { op, done, fill ->
        scope.launch {
            if (follow(job, done) { StationClient.start(op, address, fill) } != null) {
                follow(job, done) { StationClient.start("station_status", address) }?.let { status = it }
            }
        }
    }

    Row(verticalAlignment = Alignment.CenterVertically) {
        Text(
            tr("Станция {0}", address.text),
            style = MaterialTheme.typography.titleSmall,
            fontWeight = FontWeight.SemiBold,
            modifier = Modifier.weight(1f),
        )
        TextButton(onClick = refresh, enabled = !job.running) { Text(tr("Обновить")) }
    }
    val read = status
    if (read != null) {
        val state = when {
            !read.optBoolean("running", false) -> tr("остановлена")
            !read.optBoolean("answers", false) -> tr("запускается или не отвечает")
            else -> tr("на связи")
        }
        Hint(tr("Состояние: {0}", state))
        read.optString("version").takeIf { it.isNotEmpty() && it != "null" }?.let { Hint(tr("Версия службы: {0}", it)) }
        if (read.has("cores_total") && !read.isNull("cores_total")) {
            Hint(tr("Ядра на связи: {0} из {1}", read.optInt("cores_ready", 0), read.optInt("cores_total", 0)))
        }
        read.optJSONArray("cores")?.let { cores ->
            val names = (0 until cores.length()).mapNotNull { cores.optJSONObject(it)?.optString("name") }
            if (names.isNotEmpty()) Hint(tr("На станции: {0}", names.joinToString(", ")))
        }
    }

    // «Через станцию»: the gateway beside the station.
    SubTitle(tr("Подключение через станцию"))
    GatewayHint()
    if (viaStation) {
        Hint(tr("Сейчас приложение подключено через станцию: ключей ядер на телефоне нет."))
    } else {
        Hint(tr("Сейчас приложение подключено напрямую к ядрам, не через станцию."))
    }
    Action(tr("Установить / обновить шлюз"), enabled = !job.running) {
        scope.launch { installGateway(context, job, address) }
    }
    if (!viaStation) {
        Action(tr("Подключаться через станцию"), enabled = !job.running) {
            Session.setStationPreferred(context, true)
            Session.reconnect(context)
        }
    }
    Action(tr("Удалить шлюз со станции"), Act.Quiet, enabled = !job.running) { confirm = "gateway_off" }

    // Cores.
    SubTitle(tr("Ядра"))
    if (viaStation) {
        Hint(tr("Отправить ядра на станцию можно при подключении напрямую: только тогда ключи есть на телефоне."))
    } else if (!sending) {
        Action(tr("Отправить ядра на станцию"), enabled = !job.running) { sending = true }
    } else {
        var picked by remember(snapshot.cores) { mutableStateOf(snapshot.cores.filter { it.enabled }.map { it.id }.toSet()) }
        for (core in snapshot.cores) {
            Tick(core.name, core.id in picked, enabled = !job.running) { on ->
                picked = if (on) picked + core.id else picked - core.id
            }
        }
        Action(tr("Отправить выбранные ядра"), Act.Main, enabled = picked.isNotEmpty() && !job.running) {
            sending = false
            step("station_cores", tr("Ядра отправлены на станцию.")) {
                put("cores", JSONArray().also { list -> snapshot.cores.filter { it.id in picked }.forEach { list.put(it.id) } })
            }
        }
        Action(tr("Отмена"), Act.Quiet) { sending = false }
    }

    // The Telegram bot.
    SubTitle(tr("Telegram-бот"))
    if (read != null) {
        val bot = read.optJSONObject("bot")
        Hint(
            when {
                bot == null && read.optBoolean("has_token", false) -> tr("Токен есть, бот ещё не запущен.")
                bot == null -> tr("Бота на станции нет.")
                bot.optBoolean("paired", false) -> tr("Бот работает, привязано чатов: {0}.", bot.optInt("chats", 0))
                bot.optBoolean("polling", false) -> tr("Бот ждёт привязки чата.")
                else -> tr("Бот: {0}.", bot.optString("status"))
            },
        )
        read.optString("pairing_code").takeIf { it.isNotEmpty() && it != "null" }?.let { code ->
            Text(tr("Отправьте боту: /pair {0}", code), fontFamily = FontFamily.Monospace, style = MaterialTheme.typography.bodyMedium)
        }
    }
    Secret(tr("Токен бота (от @BotFather)"), token, !job.running) { token = it }
    Action(tr("Передать токен"), Act.Main, enabled = token.isNotBlank() && !job.running) {
        val given = token.trim()
        token = ""
        step("station_bot", tr("Токен передан на станцию.")) { put("token", given) }
    }
    Action(tr("Снять бота со станции"), Act.Quiet, enabled = !job.running && read?.optBoolean("has_token", false) == true) {
        confirm = "bot_off"
    }

    // The trade tape and updates.
    SubTitle(tr("Лента сделок"))
    Hint(tr("Сколько секунд ленты станция хранит вокруг сделки и с какой длительности позиции (в минутах) запись идёт как для долгой."))
    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        Number(tr("Секунд вокруг сделки"), margin, !job.running, Modifier.weight(1f)) { margin = it }
        Number(tr("Долгая позиция, мин"), longMin, !job.running, Modifier.weight(1f)) { longMin = it }
    }
    val marginS = margin.toIntOrNull()
    val longM = longMin.toIntOrNull()
    Action(tr("Сохранить окно ленты"), enabled = marginS != null && longM != null && !job.running) {
        step("station_tape", tr("Окно ленты отправлено.")) {
            put("margin_s", marginS ?: 0)
            put("long_position_min", longM ?: 0)
        }
    }
    if (read != null && read.has("auto_update") && !read.isNull("auto_update")) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text(tr("Автообновление службы"), style = MaterialTheme.typography.bodyMedium, modifier = Modifier.weight(1f))
            Switch(
                checked = read.optBoolean("auto_update", false),
                onCheckedChange = { on -> step("station_auto_update", null) { put("on", on) } },
                enabled = !job.running,
            )
        }
    }

    // Upkeep.
    SubTitle(tr("Обслуживание"))
    Action(tr("Обновить службу"), enabled = !job.running) { step("station_update", tr("Запрос обновления выполнен.")) {} }
    Action(tr("Забыть станцию"), Act.Quiet, enabled = !job.running) { confirm = "forget" }
    Action(tr("Удалить станцию с сервера"), Act.Danger, enabled = !job.running) { confirm = "remove" }

    when (confirm) {
        "forget" -> Confirm(
            tr("Забыть станцию?"),
            tr("Приложение перестанет к ней подключаться. Сама станция продолжит работать на сервере."),
            onDismiss = { confirm = null },
        ) {
            confirm = null
            scope.launch {
                Session.call(
                    JSONObject().put("op", "station_forget")
                        .put("server", JSONObject().put("host", address.host).put("port", address.port)),
                )
                onGone()
            }
        }
        "remove" -> Confirm(
            tr("Удалить станцию с сервера?"),
            tr("Бот и лента сделок на сервере остановятся, их данные будут удалены, шлюз MoonMobile — тоже. Это нельзя отменить."),
            onDismiss = { confirm = null },
        ) {
            confirm = null
            scope.launch {
                // The gateway first: it lives on the station's keys.
                follow(job) { StationClient.start("station_gateway", address) { put("remove", true) } }
                if (follow(job, tr("Станция удалена с сервера.")) { StationClient.start("station_remove", address) } != null) {
                    Session.setStationPreferred(context, false)
                    onGone()
                    if (viaStation) Session.disconnect(context)
                }
            }
        }
        "gateway_off" -> Confirm(
            tr("Удалить шлюз со станции?"),
            tr("Подключаться через станцию станет нельзя, пока шлюз не установлен снова. Сама станция и её бот продолжат работать."),
            onDismiss = { confirm = null },
        ) {
            confirm = null
            scope.launch {
                if (follow(job, tr("Шлюз удалён со станции.")) {
                        StationClient.start("station_gateway", address) { put("remove", true) }
                    } != null
                ) {
                    Session.setStationPreferred(context, false)
                    if (viaStation) Session.reconnect(context)
                }
            }
        }
        "bot_off" -> Confirm(
            tr("Снять бота со станции?"),
            tr("Бот на сервере выключится, токен и привязки чатов будут удалены со станции."),
            onDismiss = { confirm = null },
        ) {
            confirm = null
            step("station_bot", tr("Бот снят со станции.")) { put("off", true) }
        }
    }
}

@Composable
private fun JobLog(job: StationJob) {
    if (job.running) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            CircularProgressIndicator(modifier = Modifier.size(16.dp), strokeWidth = 2.dp, color = Palette.accent)
            Spacer(Modifier.width(8.dp))
            Text(tr("Выполняется…"), style = MaterialTheme.typography.labelMedium, color = Palette.textDim)
        }
    }
    for (line in job.lines.takeLast(12)) {
        Text("• $line", style = MaterialTheme.typography.labelMedium, color = Palette.textDim)
    }
    job.error?.let { Problem(it) }
    job.done?.let { Text(it, style = MaterialTheme.typography.bodyMedium, color = Palette.green) }
}

/** How much an action of the station card weighs; one look per weight across the whole card. */
private enum class Act { Main, Plain, Quiet, Danger }

/**
 * One action of the station card: as wide as the card, its label centred.
 *
 * Every action takes a line of its own. Side by side, the longer label of a pair broke into
 * several lines at a large font and each pair broke its own way; a line each fits every label
 * here on one line and keeps the card even. No trailing dots on a label that opens a question:
 * they read as a label cut short.
 */
@Composable
private fun Action(label: String, kind: Act = Act.Plain, enabled: Boolean = true, onClick: () -> Unit) {
    val wide = Modifier.fillMaxWidth()
    when (kind) {
        Act.Main -> Button(onClick = onClick, modifier = wide, enabled = enabled) {
            Text(label, textAlign = TextAlign.Center)
        }
        Act.Plain -> OutlinedButton(onClick = onClick, modifier = wide, enabled = enabled) {
            Text(label, textAlign = TextAlign.Center)
        }
        Act.Quiet, Act.Danger -> TextButton(onClick = onClick, modifier = wide, enabled = enabled) {
            // A disabled button dims its own label; red is for one that can be pressed.
            Text(label, textAlign = TextAlign.Center, color = if (kind == Act.Danger && enabled) Palette.red else Color.Unspecified)
        }
    }
}

@Composable
private fun Hint(text: String) {
    Text(text, style = MaterialTheme.typography.labelMedium, color = Palette.textDim)
}

@Composable
private fun Problem(text: String) {
    Text(text, style = MaterialTheme.typography.labelMedium, color = Palette.red)
}

@Composable
private fun SubTitle(text: String) {
    Text(
        text,
        style = MaterialTheme.typography.titleSmall,
        fontWeight = FontWeight.SemiBold,
        modifier = Modifier.padding(top = 8.dp),
    )
}

@Composable
private fun Tick(label: String, checked: Boolean, enabled: Boolean = true, onChange: (Boolean) -> Unit) {
    Row(verticalAlignment = Alignment.CenterVertically) {
        Checkbox(
            checked = checked,
            onCheckedChange = onChange,
            enabled = enabled,
            colors = CheckboxDefaults.colors(checkedColor = Palette.accent),
        )
        Text(label, style = MaterialTheme.typography.bodyMedium)
    }
}

@Composable
private fun Secret(label: String, value: String, enabled: Boolean, onChange: (String) -> Unit) {
    OutlinedTextField(
        value = value,
        onValueChange = onChange,
        label = { Text(label) },
        singleLine = true,
        enabled = enabled,
        visualTransformation = PasswordVisualTransformation(),
        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password),
        modifier = Modifier.fillMaxWidth(),
    )
}

@Composable
private fun Number(label: String, value: String, enabled: Boolean, modifier: Modifier, onChange: (String) -> Unit) {
    OutlinedTextField(
        value = value,
        onValueChange = { text -> onChange(text.filter { it.isDigit() }.take(6)) },
        label = { Text(label) },
        singleLine = true,
        enabled = enabled,
        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
        modifier = modifier,
    )
}

@Composable
private fun Confirm(title: String, text: String, onDismiss: () -> Unit, onYes: () -> Unit) {
    MoonDialog(
        onDismissRequest = onDismiss,
        title = { Text(title) },
        text = { Text(text) },
        confirmButton = { TextButton(onClick = onYes) { Text(tr("Да")) } },
        dismissButton = { TextButton(onClick = onDismiss) { Text(tr("Нет")) } },
    )
}

/** A Linux login name, as the bridge checks it too (station::login_name). */
private val LOGIN_NAME = Regex("^[a-z_][a-z0-9_-]{0,31}$")
