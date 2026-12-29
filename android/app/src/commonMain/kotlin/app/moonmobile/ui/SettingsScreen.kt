package app.moonmobile.ui

import kotlin.math.roundToInt
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.foundation.Image
import app.moonmobile.core.ChartPrefs
import app.moonmobile.core.SESSION_DAY
import app.moonmobile.core.SESSION_MONTH
import app.moonmobile.core.SESSION_NEVER
import app.moonmobile.core.GRID_LEVELS
import app.moonmobile.core.BACKGROUND_THEME
import app.moonmobile.core.BACKGROUND_DARK_GRAY
import app.moonmobile.core.BACKGROUND_LIGHT_GRAY
import androidx.compose.ui.unit.sp
import androidx.compose.ui.draw.rotate
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.size
import androidx.compose.material3.Button
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Checkbox
import androidx.compose.material3.CheckboxDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.RadioButton
import androidx.compose.material3.RadioButtonDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import app.moonmobile.core.AppPrefs
import app.moonmobile.core.Core
import app.moonmobile.core.AppLock
import app.moonmobile.core.Session
import app.moonmobile.core.Sounds
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import app.moonmobile.core.Notifier
import app.moonmobile.core.NotifySettings
import app.moonmobile.core.Snapshot
import app.moonmobile.core.ThemeMode
import app.moonmobile.core.StationClient
import app.moonmobile.core.HomeWidget
import app.moonmobile.core.WidgetFeed
import app.moonmobile.json.JSONObject
import app.moonmobile.platform.PlatformContext as Context
import app.moonmobile.platform.ioDispatcher
import app.moonmobile.platform.Platform
import app.moonmobile.text.tr
import app.moonmobile.text.I18n

/** The gear's screen: the theme and which push notifications come. */
@Composable
internal fun SettingsScreen(snapshot: Snapshot?, onBack: () -> Unit) {
    BackHandler(onBack = onBack)
    val context = platformContext()
    val theme by AppPrefs.theme.collectAsState()
    val uiScale by AppPrefs.uiScale.collectAsState()
    // What the app picks by itself; the platform's density lies under the app's scaled one.
    val autoScale = autoUiScale(smallestScreenWidthDp())
    val tablet = isTablet()
    val notify by AppPrefs.notify.collectAsState()
    var allowed by remember { mutableStateOf(Notifier.allowed(context)) }
    val ask = rememberNotificationPermission { allowed = Notifier.allowed(context) }
    val change: (NotifySettings) -> Unit = { AppPrefs.setNotify(context, it) }
    // The exchanges opened in the push section's strategy list.
    val openExchanges = remember { mutableStateMapOf<String, Boolean>() }
    val overrides by AppPrefs.overrides.collectAsState()
    val changeOverride: (Long, AppPrefs.CoreOverride) -> Unit = { id, value ->
        val before = overrides[id]
        AppPrefs.setCoreOverrides(context, overrides + (id to value))
        // At once, not at the next connect: the core connects or drops now, the colour shows now.
        val on = value.active
        if (on != null && on != before?.active) {
            Session.send(JSONObject().put("op", "set_core_active").put("core", id).put("on", on))
        }
        val color = value.color
        if (color != null && color != before?.color) {
            Session.send(JSONObject().put("op", "set_core_color").put("core", id).put("color", color))
        }
    }
    var removingCore by remember { mutableStateOf<Core?>(null) }
    val scope = rememberCoroutineScope()
    var coresOpen by remember { mutableStateOf(AppPrefs.flag(context, "settings_cores_open", false)) }
    var addingCore by remember { mutableStateOf(false) }
    var exportNote by remember { mutableStateOf<String?>(null) }
    val appState by Session.state.collectAsState()
    val lock by AppLock.settings.collectAsState()
    var lockDialog by remember { mutableStateOf<String?>(null) }
    var connectionNote by remember { mutableStateOf<String?>(null) }
    val pickServers = rememberDocumentPicker { uri ->
        if (uri != null) {
            Session.importServers(context, uri)
            connectionNote = tr("servers.enc заменён. Нажмите «Переподключиться»: если у нового файла другой пароль, приложение его спросит.")
        }
    }
    val pickSettings = rememberDocumentPicker { uri ->
        if (uri != null) {
            Session.importSettings(context, uri)
            connectionNote = tr("settings.toml загружен. Настройки ядер применятся после переподключения.")
        }
    }
    // The user's own detect sounds, re-read after each change.
    var userSounds by remember { mutableStateOf(Sounds.userFiles(context)) }
    var soundsOpen by remember { mutableStateOf(AppPrefs.flag(context, "settings_sounds_open", false)) }
    var soundNote by remember { mutableStateOf<String?>(null) }
    var logFiles by remember { mutableStateOf(AppPrefs.flag(context, "log_files", true)) }
    var logPeriod by remember {
        mutableStateOf(AppPrefs.text(context, "log_period", "").toLongOrNull()?.takeIf { p -> LOG_PERIODS.any { it.first == p } } ?: 86_400_000L)
    }
    var logNote by remember { mutableStateOf<String?>(null) }
    var showUpdate by remember { mutableStateOf(false) }
    var showChanges by remember { mutableStateOf(false) }
    var showDiagnostics by remember { mutableStateOf(false) }
    var showLog by remember { mutableStateOf(false) }
    val saveLogTo = rememberFolderPicker { tree ->
        if (tree != null) {
            scope.launch {
                logNote = Session.exportLogs(context, logPeriod).fold(
                    onSuccess = { path ->
                        withContext(ioDispatcher) {
                            val name = path.substringAfterLast('/')
                            writeIntoFolder(context, tree, name, readFileBytes(path), "text/plain") ?: tr("Сохранено: {0}", name)
                        }
                    },
                    onFailure = { it.message },
                )
            }
        }
    }
    val missingSounds by Sounds.missing.collectAsState()
    var soundFor by remember { mutableStateOf<String?>(null) }
    val pickSoundFor = rememberDocumentPicker { uri ->
        val name = soundFor
        if (uri != null && name != null) {
            scope.launch {
                val result = withContext(ioDispatcher) { Sounds.importAs(context, uri, name) }
                soundNote = result.fold(
                    onSuccess = { tr("Звук «{0}» добавлен", name) },
                    onFailure = { tr("Не удалось добавить: {0}", it.message) },
                )
                userSounds = Sounds.userFiles(context)
            }
        }
    }
    val pickSound = rememberDocumentPicker { uri ->
        if (uri != null) {
            scope.launch {
                val result = withContext(ioDispatcher) { Sounds.import(context, uri) }
                soundNote = result.fold(
                    onSuccess = { tr("Добавлен: {0}", it) },
                    onFailure = { tr("Не удалось добавить: {0}", it.message) },
                )
                userSounds = Sounds.userFiles(context)
            }
        }
    }
    val saveTo = rememberFolderPicker { tree ->
        if (tree != null) {
            scope.launch {
                exportNote = withContext(ioDispatcher) { exportToFolder(context, tree) }
            }
        }
    }
    val share: () -> Unit = {
        scope.launch {
            val problem = withContext(ioDispatcher) { shareExport(context) }
            exportNote = problem
        }
    }

    val chartPrefs by ChartPrefs.layers(context).collectAsState()
    val exitWarnings by AppPrefs.exitWarnings.collectAsState()
    val pendingUpdate = pendingUpdateVersion()
    // "" while the app follows the phone's language.
    var langChoice by remember { mutableStateOf(I18n.choice(context)) }
    // One group open at a time, remembered between visits; a tap on the open one folds it.
    var open by remember {
        mutableStateOf(SettingsGroup.entries.firstOrNull { it.name == AppPrefs.text(context, "settings_open", "") })
    }
    val listState = rememberLazyListState()
    val toggle: (SettingsGroup) -> Unit = { group ->
        val next = if (open == group) null else group
        open = next
        AppPrefs.setText(context, "settings_open", next?.name.orEmpty())
    }
    // The open group's header goes to the top once the list has folded the others: then it is
    // the group's own index.
    LaunchedEffect(open) {
        open?.let { listState.animateScrollToItem(it.ordinal) }
    }
    // The strategies to choose for trade notifications: the cores' whole lists again, as on the
    // Strategies tab — a strategy deleted from MoonTerminal leaves only with a full list.
    val choosingStrategies = open == SettingsGroup.NOTIFY && notify.trades && !notify.allStrategies
    LaunchedEffect(choosingStrategies) {
        if (choosingStrategies) Session.send(JSONObject().put("op", "refresh_strategies"))
    }
    // What each folded group says about itself, and which ones want a look.
    val allCores = snapshot?.cores.orEmpty()
    // How the app reaches its cores, said first on the cards that are seen without opening
    // anything: the two ways look the same everywhere else.
    val road = when {
        appState.demo -> tr("демо")
        appState.viaStation -> tr("через станцию")
        else -> tr("напрямую")
    }
    val summaries = mapOf(
        SettingsGroup.CORES to when {
            allCores.isEmpty() -> tr("{0} · ядра ещё не подключены", road)
            else -> tr("{0} · {1} {2} · на связи ", road, allCores.size, plural(allCores.size, tr("ядро"), tr("ядра"), tr("ядер"))) +
                allCores.count { it.status == "ready" }
        },
        SettingsGroup.WIDGET to tr("сутки с {0}", clockText(WidgetFeed.dayEndMinutes(context))),
        SettingsGroup.STATION to (
            StationClient.saved(context)?.let {
                tr("на сервере {0} · ", it.text) +
                    if (appState.viaStation) tr("приложение подключено через неё") else tr("приложение подключено напрямую")
            } ?: tr("не установлена")
        ),
        SettingsGroup.CHART to (
            listOf(
                tr("марк-прайс") to chartPrefs.markLine,
                tr("ликвидации") to chartPrefs.liquidations,
            ).joinToString(" · ") { (name, on) -> "$name ${if (on) tr("вкл") else tr("выкл")}" } +
                tr(" · детекты ") + (if (chartPrefs.compactDetects) tr("компактные") else tr("полные")) +
                tr(" · сетка ") + (if (chartPrefs.gridStatic) tr("статическая") else tr("динамическая"))
            ),
        SettingsGroup.NOTIFY to if (!allowed) {
            tr("Android не разрешил уведомления")
        } else {
            val on = listOf(notify.coreLost, notify.trades, notify.ping, notify.cpu, notify.memory, notify.apiLimits)
            tr("включено {0} из {1}", on.count { it }, on.size)
        },
        SettingsGroup.SOUNDS to when {
            !notify.sounds -> tr("выключены")
            missingSounds.isNotEmpty() -> tr("нет в приложении: {0}", missingSounds.size)
            notify.soundsMedia -> tr("включены · громкостью медиа")
            else -> tr("включены · громкостью уведомлений")
        },
        SettingsGroup.THEME to tr("{0} · масштаб {1}", theme.title, percent(uiScale ?: autoScale)),
        // Each language by its own name, so it reads whatever the screen speaks.
        SettingsGroup.LANGUAGE to (I18n.languages.firstOrNull { it.first == I18n.lang }?.second ?: I18n.lang) +
            if (langChoice.isEmpty()) " · " + tr("как в телефоне") else "",
        SettingsGroup.SECURITY to when {
            !lock.passwordSet -> tr("пароль на вход не задан")
            // What really opens the app, not what is ticked: see `AppLock.opensWith`.
            else -> AppLock.opensWith(lock, AppLock.kinds(context)).let { opens ->
                listOfNotNull(
                    tr("пароль"),
                    tr("отпечаток").takeIf { opens.finger },
                    tr("лицо").takeIf { opens.face },
                )
            }.joinToString(" + ") + tr(" · блок через ") + when (lock.afterSec) {
                10 -> tr("10 с")
                60 -> tr("1 мин")
                300 -> tr("5 мин")
                900 -> tr("15 мин")
                else -> tr("{0} с", lock.afterSec)
            }
        },
        SettingsGroup.TRANSFER to tr("settings.toml и servers.enc для другого устройства"),
        SettingsGroup.LOG to if (logFiles) tr("записывается · хранится 10 суток") else tr("не записывается"),
        SettingsGroup.UPDATE to (pendingUpdate?.let { tr("доступна v{0}", it) } ?: tr("установлена v{0}", Session.appVersion(context))),
    )
    val attention = buildSet {
        if (!allowed) add(SettingsGroup.NOTIFY)
        if (notify.sounds && missingSounds.isNotEmpty()) add(SettingsGroup.SOUNDS)
        if (pendingUpdate != null) add(SettingsGroup.UPDATE)
        if (allCores.any { it.active && it.status == "failed" }) add(SettingsGroup.CORES)
    }

    Column(
        modifier = Modifier
            .fillMaxSize()
            .background(Palette.background)
            .safeDrawingPaddingScaled(),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 4.dp, vertical = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            TextButton(onClick = onBack) { Text(tr("← Назад")) }
            Text(tr("Настройки"), style = MaterialTheme.typography.titleMedium, color = Palette.text)
        }
        LazyColumn(
            state = listState,
            contentPadding = PaddingValues(start = 12.dp, end = 12.dp, bottom = 24.dp),
            modifier = Modifier.fillMaxSize(),
        ) {
            val cores = snapshot?.cores.orEmpty()
            for (group in SettingsGroup.entries) {
                val isOpen = open == group
                item(key = "group-${group.name}") {
                    GroupHeader(
                        group = group,
                        summary = summaries[group].orEmpty(),
                        open = isOpen,
                        attention = group in attention,
                        modifier = Modifier.animateItem(),
                    ) { toggle(group) }
                }
                if (!isOpen) continue
                when (group) {
                    SettingsGroup.CORES -> {
                        val station = StationClient.saved(context)
                        body {
                            RoadMark(
                                when {
                                    appState.demo -> tr("Сейчас: демо-режим, без ядер")
                                    appState.viaStation -> tr("Сейчас: через станцию {0}", station?.text.orEmpty()).trim()
                                    else -> tr("Сейчас: напрямую к ядрам")
                                },
                            )
                        }
                        if (appState.viaStation) {
                            body {
                                Note(
                                    tr("Подключено через станцию {0}: ключи ядер на сервере, на телефоне их нет. Ядра добавляются на станцию из MoonTerminal или с телефона при подключении напрямую.", station?.text.orEmpty()),
                                )
                            }
                            if (appState.hasServersFile) {
                                body {
                                    OutlinedButton(onClick = {
                                        Session.setStationPreferred(context, false)
                                        Session.reconnect(context)
                                        onBack()
                                    }) { Text(tr("Подключаться напрямую")) }
                                }
                            }
                        } else {
                            body {
                                FileLine("servers.enc", tr("список ядер, зашифрован паролем"), tr("Заменить")) {
                                    pickServers.launch(arrayOf("*/*"))
                                }
                            }
                            body {
                                FileLine(
                                    "settings.toml",
                                    if (appState.hasSettingsFile) tr("загружен") else tr("не загружен (необязательно)"),
                                    if (appState.hasSettingsFile) tr("Заменить") else tr("Загрузить"),
                                ) { pickSettings.launch(arrayOf("*/*")) }
                            }
                            if (station != null && !appState.demo) {
                                body {
                                    Row(verticalAlignment = Alignment.CenterVertically) {
                                        Text(
                                            tr("Можно подключаться через станцию {0}: ключи ядер будут только на сервере.", station.text),
                                            style = MaterialTheme.typography.bodySmall,
                                            color = Palette.textDim,
                                            modifier = Modifier.weight(1f),
                                        )
                                        TextButton(onClick = {
                                            Session.setStationPreferred(context, true)
                                            Session.reconnect(context)
                                            onBack()
                                        }) { Text(tr("Через станцию")) }
                                    }
                                }
                            }
                        }
                        if (appState.savedPassword && !appState.viaStation) {
                            body {
                                Row(verticalAlignment = Alignment.CenterVertically) {
                                    Text(
                                        tr("Пароль servers.enc сохранён: приложение подключается само при запуске."),
                                        style = MaterialTheme.typography.bodySmall,
                                        color = Palette.textDim,
                                        modifier = Modifier.weight(1f),
                                    )
                                    TextButton(onClick = {
                                        Session.forgetPassword(context)
                                        connectionNote = tr("При следующем запуске приложение спросит пароль servers.enc")
                                    }) { Text(tr("Забыть")) }
                                }
                            }
                        }
                        body {
                            OutlinedButton(onClick = {
                                Session.reconnect(context)
                                onBack()
                            }) { Text(tr("Переподключиться")) }
                        }
                        connectionNote?.let { body { Note(it) } }

                        body {
                            FoldHeading(tr("Подключенные ядра к приложению"), cores.size, coresOpen) {
                                coresOpen = !coresOpen
                                AppPrefs.setFlag(context, "settings_cores_open", coresOpen)
                            }
                        }
                        if (coresOpen) {
                            if (cores.isEmpty()) {
                                body { Note(tr("Список ядер появится, когда приложение подключится.")) }
                            }
                            for (core in cores) {
                                body(key = "core-${core.id}") {
                                    CoreRow(
                                        core,
                                        overrides[core.id],
                                        onRemove = if (appState.demo) null else ({ removingCore = core }),
                                    ) { changeOverride(core.id, it) }
                                }
                            }
                            body {
                                Note(
                                    tr("Круглая стрелка — перезагрузить ядро: стратегии останавливаются, неисполненные входы снимаются, ядро перезапускается и стратегии запускаются снова. Переключатель — подключается ли приложение к ядру, срабатывает сразу; выключенное ядро остаётся в списке. Квадрат — цвет ядра. ✕ — удалить ядро") +
                                        if (appState.viaStation) tr(" со станции.") else tr(" из приложения."),
                                )
                            }
                        }
                        if (!appState.viaStation) {
                            body {
                                OutlinedButton(
                                    onClick = { addingCore = true },
                                    enabled = snapshot != null,
                                    modifier = Modifier.padding(top = 4.dp),
                                ) { Text(tr("Добавить подключение к ядру")) }
                            }
                        }
                    }
                    SettingsGroup.WIDGET -> {
                        body(key = "widget") { WidgetSettings() }
                    }
                    SettingsGroup.STATION -> {
                        body(key = "station") { StationPanel(appState.snapshot) }
                    }
                    SettingsGroup.CHART -> {
                        body {
                            var gap by remember { mutableStateOf(AppPrefs.flag(context, "show_liq_gap", true)) }
                            Check(tr("Расстояние до ликвидации"), gap, hint = "Liq %") {
                                gap = it
                                AppPrefs.setFlag(context, "show_liq_gap", it)
                            }
                        }
                        body(key = "chart-mark") {
                            Check(
                                tr("Марк-прайс"),
                                chartPrefs.markLine,
                                hint = tr("Оранжевая ступенчатая линия на фьючерсах, как в Moonbot: рыночная марк-цена контракта, засечка на каждом обновлении."),
                            ) { ChartPrefs.setMarkLine(context, it) }
                        }
                        body(key = "chart-liq") {
                            Check(
                                tr("Ликвидации"),
                                chartPrefs.liquidations,
                                hint = tr("Жёлтые точки там, где на рынке ликвидировали позиции."),
                            ) { ChartPrefs.setLiquidations(context, it) }
                        }
                        body(key = "chart-detects") {
                            Text(
                                tr("Детекты справа от графика"),
                                style = MaterialTheme.typography.bodyMedium,
                                color = Palette.text,
                                modifier = Modifier.padding(top = 8.dp),
                            )
                        }
                        body(key = "chart-detects-full") {
                            Choice(tr("Полные — с графиком дня, изменением за 1ч и 24ч, стратегией"), selected = !chartPrefs.compactDetects) {
                                ChartPrefs.setCompactDetects(context, false)
                            }
                        }
                        body(key = "chart-detects-compact") {
                            Choice(tr("Компактные — монета, изменение, тип, ядро и секунды"), selected = chartPrefs.compactDetects) {
                                ChartPrefs.setCompactDetects(context, true)
                            }
                        }
                        body(key = "chart-session") {
                            Text(
                                tr("Сессия"),
                                style = MaterialTheme.typography.bodyMedium,
                                color = Palette.text,
                                modifier = Modifier.padding(top = 8.dp),
                            )
                        }
                        body(key = "chart-session-day") {
                            Choice(tr("Сбрасывать раз в сутки"), selected = chartPrefs.session == SESSION_DAY) {
                                ChartPrefs.setSession(context, SESSION_DAY)
                            }
                        }
                        body(key = "chart-session-month") {
                            Choice(tr("Сбрасывать раз в месяц"), selected = chartPrefs.session == SESSION_MONTH) {
                                ChartPrefs.setSession(context, SESSION_MONTH)
                            }
                        }
                        body(key = "chart-session-never") {
                            Choice(tr("Не сбрасывать сессию"), selected = chartPrefs.session == SESSION_NEVER) {
                                ChartPrefs.setSession(context, SESSION_NEVER)
                            }
                        }
                        body(key = "chart-join-split") {
                            Check(tr("Разделение и объединение ордеров"), chartPrefs.joinSplit) {
                                ChartPrefs.setJoinSplit(context, it)
                            }
                        }
                        // A phone has no room for two areas: the box is a tablet's.
                        if (tablet) {
                            body(key = "chart-two-areas") {
                                Check(
                                    tr("2 рабочие области"),
                                    chartPrefs.twoAreas,
                                    hint = tr("На планшете в вертикальном положении раздел «График» делится пополам: сверху график, снизу второй график либо остальные разделы и настройки. У второго графика свои вкладки, объёмы, тейки и масштаб. «←» в нижнем графике открывает разделы, вкладка «График» в них возвращает его. В горизонтальном положении — один график на весь экран."),
                                ) { ChartPrefs.setTwoAreas(context, it) }
                            }
                        }
                        body(key = "chart-watch-head") { SubHeading(tr("Монеты станции")) }
                        body(key = "chart-watch") { WatchSection(appState.viaStation, snapshot?.cores.orEmpty()) }
                        body(key = "chart-grid") { SubHeading(tr("Сетка")) }
                        body(key = "chart-grid-dynamic") {
                            Choice(tr("Динамическая — линии на круглых ценах и времени, едут вместе с графиком"), selected = !chartPrefs.gridStatic) {
                                ChartPrefs.setGridStatic(context, false)
                            }
                        }
                        body(key = "chart-grid-static") {
                            Choice(tr("Статическая — 10 клеток по высоте, клетка = масштаб / 10 (20% → 2%); линии стоят на месте"), selected = chartPrefs.gridStatic) {
                                ChartPrefs.setGridStatic(context, true)
                            }
                        }
                        body(key = "chart-grid-level") {
                            Column(modifier = Modifier.padding(top = 6.dp)) {
                                Text(tr("Яркость сетки"), style = MaterialTheme.typography.bodyMedium, color = Palette.text)
                                Spacer(Modifier.height(6.dp))
                                Steps(GRID_LEVELS, chartPrefs.gridLevel) { ChartPrefs.setGridLevel(context, it) }
                            }
                        }
                        body(key = "chart-background") {
                            Text(
                                tr("Фон графика"),
                                style = MaterialTheme.typography.bodyMedium,
                                color = Palette.text,
                                modifier = Modifier.padding(top = 8.dp),
                            )
                        }
                        // Each theme has its own, so the chart changes with the theme.
                        body(key = "chart-background-dark") {
                            BackgroundSteps(
                                tr("В тёмной теме"),
                                listOf(
                                    BACKGROUND_THEME to tr("Чёрный"),
                                    BACKGROUND_DARK_GRAY to tr("Тёмно-серый"),
                                    BACKGROUND_LIGHT_GRAY to tr("Светло-серый"),
                                ),
                                chartPrefs.backgroundDark,
                            ) { ChartPrefs.setBackground(context, light = false, background = it) }
                        }
                        body(key = "chart-background-light") {
                            BackgroundSteps(
                                tr("В светлой теме"),
                                listOf(
                                    BACKGROUND_THEME to tr("Белый"),
                                    BACKGROUND_LIGHT_GRAY to tr("Светло-серый"),
                                    BACKGROUND_DARK_GRAY to tr("Тёмно-серый"),
                                ),
                                chartPrefs.backgroundLight,
                            ) { ChartPrefs.setBackground(context, light = true, background = it) }
                        }
                        body {
                            Check(
                                tr("Поток сделок для графиков"),
                                appState.chartsEnabled,
                                hint = tr("Пока график открыт, ядро шлёт поток сделок биржи — это трафик. Без галочки — только счета, ордера и стратегии. Меняется со следующего подключения."),
                            ) {
                                Session.setChartsEnabled(context, it)
                                connectionNote = tr("Применится после переподключения")
                            }
                        }
                    }
                    SettingsGroup.NOTIFY -> {
                        if (!allowed) {
                            body {
                                Column(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .clip(RoundedCornerShape(8.dp))
                                        .background(Palette.surfaceHigh)
                                        .padding(12.dp),
                                ) {
                                    Text(
                                        tr("Android не разрешил приложению показывать уведомления."),
                                        color = Palette.text,
                                    )
                                    Spacer(Modifier.padding(top = 6.dp))
                                    Button(onClick = {
                                        ask.launch(null)
                                    }) { Text(tr("Разрешить")) }
                                }
                            }
                        }
                        body {
                            Note(
                                tr("Приходят, пока приложение подключено к ядрам и не открыто на экране, в том числе с выключенным экраном; одного рода собираются в одно уведомление со списком. На Vivo отключите для MoonMobile ограничение работы в фоне."),
                            )
                        }
                        body {
                            Check(tr("Ядро потеряло связь"), notify.coreLost) { change(notify.copy(coreLost = it)) }
                        }
                        body {
                            Check(tr("Сделки"), notify.trades) { change(notify.copy(trades = it)) }
                        }
                        body {
                            Check(
                                tr("Только вход в позицию"),
                                notify.entriesOnly,
                                enabled = notify.trades,
                                hint = tr("Выключено — также о выставленном ордере на вход"),
                                indent = true,
                            ) { change(notify.copy(entriesOnly = it)) }
                        }
                        body {
                            Choice(tr("Все типы стратегий"), notify.allStrategies, enabled = notify.trades, indent = true) {
                                change(notify.copy(allStrategies = true))
                            }
                        }
                        body {
                            Choice(tr("Только выбранные типы стратегий"), !notify.allStrategies, enabled = notify.trades, indent = true) {
                                change(notify.copy(allStrategies = false))
                            }
                        }
                        if (notify.trades && !notify.allStrategies) {
                            val cores = snapshot?.cores.orEmpty().filter { it.active }
                            if (cores.isEmpty()) {
                                body { Note(tr("Список стратегий появится, когда ядра подключатся.")) }
                            }
                            // One folding list per exchange; inside it the strategies of its cores.
                            val groups = cores.groupBy { exchangeGroupTitle(it) }.toList().sortedBy { it.first }
                            for ((title, groupCores) in groups) {
                                val byCore = groupCores.map { core ->
                                    core to snapshot?.strategies.orEmpty().filter { it.core == core.id }
                                }
                                val keys = byCore.flatMap { (core, list) -> list.map { "${core.id}:${it.id}" } }
                                val open = openExchanges[title] == true
                                body(key = "push-exchange-$title") {
                                    ExchangeGroupRow(
                                        title = title,
                                        brand = groupCores.first().brand,
                                        chosen = keys.count { it in notify.strategies },
                                        total = keys.size,
                                        open = open,
                                        onOpen = { openExchanges[title] = !open },
                                        onAll = { on ->
                                            change(
                                                notify.copy(
                                                    strategies = if (on) notify.strategies + keys else notify.strategies - keys.toSet(),
                                                ),
                                            )
                                        },
                                    )
                                }
                                if (open) {
                                    for ((core, strategies) in byCore) {
                                        if (byCore.size > 1) {
                                            body(key = "push-core-${core.id}") {
                                                Text(
                                                    core.name,
                                                    style = MaterialTheme.typography.labelLarge,
                                                    fontWeight = FontWeight.SemiBold,
                                                    color = Palette.accent,
                                                    modifier = Modifier.padding(start = 48.dp, top = 6.dp),
                                                )
                                            }
                                        }
                                        for (strategy in strategies) {
                                            val key = "${core.id}:${strategy.id}"
                                            body(key = "push-strategy-$key") {
                                                Check(
                                                    strategy.name.ifEmpty { tr("без имени") },
                                                    key in notify.strategies,
                                                    hint = strategy.kind.ifEmpty { null },
                                                    indent = true,
                                                    deep = true,
                                                ) { change(notify.copy(strategies = notify.strategies.toggled(key, it))) }
                                            }
                                        }
                                        if (strategies.isEmpty()) {
                                            body(key = "push-empty-${core.id}") {
                                                Note(tr("{0}: стратегий нет или ядро ещё не прислало их.", core.name), indent = true)
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        body { HorizontalDivider(modifier = Modifier.padding(vertical = 6.dp), color = Palette.outline) }
                        body {
                            Check(
                                tr("Высокий пинг ядра к бирже"),
                                notify.ping,
                                hint = tr("От 250 мс, у HyperLiquid — от 1000 мс, дольше 10 секунд."),
                            ) { change(notify.copy(ping = it)) }
                        }
                        body {
                            Check(
                                tr("Процессор 90% свыше 1 минуты"),
                                notify.cpu,
                                hint = tr("Одно уведомление на сервер, сколько бы ядер на нём ни было."),
                            ) { change(notify.copy(cpu = it)) }
                        }
                        body {
                            Check(
                                tr("Оперативная память"),
                                notify.memory,
                                hint = tr("Когда на сервере свободно меньше 150 МБ. Одно уведомление на сервер, сколько бы ядер на нём ни было."),
                            ) { change(notify.copy(memory = it)) }
                        }
                        body {
                            Check(
                                tr("Превышены лимиты API"),
                                notify.apiLimits,
                                hint = tr("Ошибки лимитов API бирж. У HyperLiquid — когда остаток запросов в сутки опускается до 5%."),
                            ) { change(notify.copy(apiLimits = it)) }
                        }
                        body { HorizontalDivider(modifier = Modifier.padding(vertical = 6.dp), color = Palette.outline) }
                        body {
                            Check(
                                tr("Предупреждать при выходе"),
                                exitWarnings,
                                hint = tr("Окно перед закрытием приложения, если остались ордера или позиции, выставленные с телефона, или слежун выключен с телефона. Выключенный в MoonTerminal или в самом боте слежун не в счёт."),
                            ) { AppPrefs.setExitWarnings(context, it) }
                        }
                    }
                    SettingsGroup.SOUNDS -> {
                        body {
                            Check(
                                tr("Звук детектов"),
                                notify.sounds,
                                hint = tr("Как в MoonTerminal: играет звук, выбранный в стратегии, когда у неё в Moonbot включён звуковой сигнал."),
                            ) { change(notify.copy(sounds = it)) }
                        }
                        body {
                            Check(
                                tr("Громкость детектов"),
                                notify.soundsMedia,
                                hint = tr("Громкостью медиа: слышно, даже когда звук уведомлений на телефоне выключен. Без галочки — громкостью уведомлений."),
                            ) { change(notify.copy(soundsMedia = it)) }
                        }
                        body {
                            var picking by remember { mutableStateOf(false) }
                            val custom = userSounds.map { it.nameWithoutExtension }
                            val choices = (custom + Sounds.builtIn).distinct()
                            TextButton(onClick = { picking = true }) {
                                Text("MiniSpread · " + notify.miniSound.ifBlank { tr("Звук стратегии") })
                            }
                            androidx.compose.material3.DropdownMenu(expanded = picking, onDismissRequest = { picking = false }) {
                                for (name in listOf("") + choices) {
                                    androidx.compose.material3.DropdownMenuItem(
                                        text = { Text(name.ifBlank { tr("Звук стратегии") }) },
                                        onClick = {
                                            picking = false
                                            change(notify.copy(miniSound = name))
                                            if (name.isNotEmpty()) Sounds.preview(context, name)
                                        },
                                    )
                                }
                            }
                        }
                        if (missingSounds.isNotEmpty()) {
                            body { SubHeading(tr("Нет в приложении")) }
                            body {
                                Note(
                                    tr("Эти звуки выбраны в стратегиях Moonbot, но в приложении их нет — вместо них играет стандартный. Загрузите файл: он сохранится под тем же именем."),
                                )
                            }
                            for (name in missingSounds.sorted()) {
                                body(key = "missing-sound-$name") {
                                    FileLine(name, tr("звук из Moonbot"), tr("Загрузить")) {
                                        soundFor = name
                                        pickSoundFor.launch(arrayOf("audio/*"))
                                    }
                                }
                            }
                        }
                        body {
                            OutlinedButton(
                                onClick = { pickSound.launch(arrayOf("audio/*")) },
                                modifier = Modifier.padding(top = 4.dp),
                            ) { Text(tr("Добавить свой звук")) }
                        }
                        soundNote?.let { body { Note(it) } }
                        body {
                            Note(
                                tr("Файл с тем же именем, что звук в Moonbot, заменяет встроенный. Файл «19_Имя.wav» получает номер 19 — его можно выбрать в стратегии по номеру."),
                            )
                        }
                        body {
                            FoldHeading(tr("Все звуки"), userSounds.size + Sounds.builtIn.size, soundsOpen) {
                                soundsOpen = !soundsOpen
                                AppPrefs.setFlag(context, "settings_sounds_open", soundsOpen)
                            }
                        }
                        if (soundsOpen) {
                            body { SubHeading(tr("Свои звуки")) }
                            if (userSounds.isEmpty()) {
                                body { Note(tr("Пока нет. Подойдут wav, mp3, ogg, m4a, aac и flac.")) }
                            }
                            for (file in userSounds) {
                                body(key = "user-sound-${file.name}") {
                                    SoundRow(file.name, onPlay = { Sounds.preview(context, file.nameWithoutExtension) }) {
                                        Sounds.delete(file)
                                        userSounds = Sounds.userFiles(context)
                                    }
                                }
                            }
                            body { SubHeading(tr("Звуки Moonbot")) }
                            Sounds.builtIn.forEachIndexed { index, name ->
                                body(key = "sound-$name") {
                                    SoundRow("${index + 1}. $name", onPlay = { Sounds.preview(context, name) }, onDelete = null)
                                }
                            }
                        }
                    }
                    SettingsGroup.THEME -> {
                        for (mode in ThemeMode.entries) {
                            body {
                                Choice(mode.title, selected = theme == mode) { AppPrefs.setTheme(context, mode) }
                            }
                        }
                        if (theme == ThemeMode.SENSOR) {
                            body { Note(ambientNote) }
                        }
                        body { SubHeading(tr("Масштаб интерфейса")) }
                        body { ScaleRow(uiScale, autoScale) { AppPrefs.setUiScale(context, it) } }
                    }
                    SettingsGroup.LANGUAGE -> {
                        val phone = I18n.phoneLanguage()
                        val phoneName = I18n.languages.firstOrNull { it.first == phone }?.second ?: phone
                        body {
                            Choice(tr("Как в телефоне ({0})", phoneName), selected = langChoice.isEmpty()) {
                                langChoice = ""
                                I18n.choose(context, "")
                            }
                        }
                        for ((code, name) in I18n.languages) {
                            body {
                                Choice(name, selected = langChoice == code) {
                                    langChoice = code
                                    I18n.choose(context, code)
                                }
                            }
                        }
                    }
                    SettingsGroup.SECURITY -> {
                        body {
                            FileLine(
                                tr("Пароль на вход"),
                                if (lock.passwordSet) tr("задан") else tr("не задан"),
                                if (lock.passwordSet) tr("Сменить") else tr("Задать"),
                            ) { lockDialog = if (lock.passwordSet) "change" else "set" }
                        }
                        if (lock.passwordSet) {
                            body { TextButton(onClick = { lockDialog = "remove" }) { Text(tr("Убрать пароль"), color = Palette.red) } }
                        }
                        // The phone's prompt takes a fingerprint, a face, or either, and chooses
                        // itself. A box is offered only for what the prompt takes here, and where
                        // it takes either the two go together: one alone could not be kept to.
                        val kinds = AppLock.kinds(context)
                        val opens = AppLock.opensWith(lock, kinds)
                        val together = kinds.finger && kinds.face
                        // A kind the prompt does not take keeps its box, disabled and saying why,
                        // unless the device has no sensor for it at all: then there is no box.
                        val noFinger = if (kinds.finger) null else biometricAbsentHint(context, face = false)
                        val noFace = if (kinds.face) null else biometricAbsentHint(context, face = true)
                        if (kinds.finger || noFinger != null) body {
                            Check(
                                tr("Вход по отпечатку пальца"),
                                opens.finger,
                                hint = when {
                                    !lock.passwordSet -> tr("Сначала задайте пароль на вход: без него отпечаток не включить.")
                                    noFinger != null -> noFinger
                                    together -> tr("Вместо пароля; пароль остаётся запасным способом. На этом телефоне Android сам выбирает между отпечатком и лицом, поэтому они включаются и выключаются вместе.")
                                    else -> tr("Вместо пароля; пароль остаётся запасным способом.")
                                },
                                enabled = lock.passwordSet && kinds.finger,
                            ) { on -> AppLock.setBiometrics(context, on, if (together) on else lock.face && kinds.face) }
                        }
                        if (kinds.face || noFace != null) body {
                            Check(
                                tr("Вход по лицу"),
                                opens.face,
                                hint = when {
                                    !lock.passwordSet -> tr("Сначала задайте пароль на вход: без него лицо не включить.")
                                    noFace != null -> noFace
                                    together -> tr("Включается и выключается вместе с отпечатком. Лицо Android предложит, только если распознавание надёжное (3D-датчик).")
                                    else -> tr("Вместо пароля; пароль остаётся запасным способом.")
                                },
                                enabled = lock.passwordSet && kinds.face,
                            ) { on -> AppLock.setBiometrics(context, if (together) on else lock.finger && kinds.finger, on) }
                        }
                        if (lock.passwordSet) {
                            body {
                                Text(
                                    tr("Блокировать, если приложение было свёрнуто дольше"),
                                    style = MaterialTheme.typography.bodyMedium,
                                    modifier = Modifier.padding(top = 6.dp),
                                )
                            }
                            for ((seconds, title) in listOf(10 to tr("10 секунд"), 60 to tr("1 минуты"), 300 to tr("5 минут"), 900 to tr("15 минут"))) {
                                body(key = "lock-after-$seconds") {
                                    Choice(title, selected = lock.afterSec == seconds) { AppLock.setAfter(context, seconds) }
                                }
                            }
                        }
                    }
                    SettingsGroup.TRANSFER -> {
                        body {
                            Note(
                                tr("Один settings.toml несёт настройки ядер из терминала и все настройки приложения; servers.enc — список ядер (зашифрован паролем). На другом устройстве выберите оба файла на стартовой странице («Перенести из MoonTerminal»). Пароль не экспортируется."),
                            )
                        }
                        body {
                            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                Button(onClick = { saveTo.launch(null) }) { Text(tr("Сохранить в папку")) }
                                OutlinedButton(onClick = { share() }) { Text(tr("Отправить")) }
                            }
                        }
                        exportNote?.let { body { Note(it) } }
                    }
                    SettingsGroup.LOG -> {
                        body {
                            Check(
                                tr("Записывать журнал в файлы"),
                                logFiles,
                                hint = tr("Подключения, ошибки, команды ядрам, уведомления и обновления. Файлы старше 10 суток удаляются сами; адреса серверов в журнале скрыты."),
                            ) {
                                logFiles = it
                                Session.setLogFiles(context, it)
                            }
                        }
                        body {
                            Text(
                                tr("Выгрузить журнал за"),
                                style = MaterialTheme.typography.bodyMedium,
                                color = Palette.text,
                                modifier = Modifier.padding(top = 6.dp),
                            )
                        }
                        for ((period, title) in LOG_PERIODS) {
                            body(key = "log-period-$period") {
                                Choice(title, selected = logPeriod == period) {
                                    logPeriod = period
                                    AppPrefs.setText(context, "log_period", period.toString())
                                }
                            }
                        }
                        body {
                            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                Button(onClick = { saveLogTo.launch(null) }) { Text(tr("Сохранить в папку")) }
                                OutlinedButton(onClick = {
                                    scope.launch {
                                        logNote = Session.exportLogs(context, logPeriod).fold(
                                            onSuccess = { path -> shareFiles(context, listOf(path), "text/plain", tr("Журнал MoonMobile")) },
                                            onFailure = { it.message },
                                        )
                                    }
                                }) { Text(tr("Отправить")) }
                            }
                        }
                        body {
                            TextButton(onClick = { showDiagnostics = true }) { Text(tr("Диагностика")) }
                            TextButton(onClick = { showLog = true }) { Text(tr("Последние записи")) }
                        }
                        logNote?.let { body { Note(it) } }
                    }
                    SettingsGroup.UPDATE -> {
                        body { UpdateSettingsBody(onInstall = { showUpdate = true }) }
                    }
                }
                item(key = "group-end-${group.name}") { GroupFooter(Modifier.animateItem()) }
            }
            item {
                val version = remember { Session.appVersion(context) }
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(top = 28.dp, bottom = 8.dp),
                    horizontalAlignment = Alignment.CenterHorizontally,
                ) {
                    HorizontalDivider(color = Palette.outline, modifier = Modifier.padding(bottom = 14.dp))
                    // The version and what it brought, side by side.
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        Column(horizontalAlignment = Alignment.End) {
                            Text(
                                "MoonMobile",
                                style = MaterialTheme.typography.labelLarge,
                                fontWeight = FontWeight.SemiBold,
                                color = Palette.textDim,
                            )
                            Text(
                                tr("версия {0}", version),
                                style = MaterialTheme.typography.labelMedium,
                                color = Palette.textDim,
                            )
                        }
                        OutlinedButton(onClick = { showChanges = true }) { Text(tr("Что нового?")) }
                    }
                }
            }
        }
    }

    if (addingCore) {
        AddCoreDialog(snapshot) { addingCore = false }
    }
    removingCore?.let { core ->
        RemoveCoreDialog(core, appState.viaStation) { note ->
            removingCore = null
            if (note != null) connectionNote = note
        }
    }
    lockDialog?.let { mode -> LockPasswordDialog(mode) { lockDialog = null } }
    if (showUpdate) UpdateDialog { showUpdate = false }
    if (showChanges) ChangesDialog { showChanges = false }
    if (showDiagnostics) DiagnosticsDialog { showDiagnostics = false }
    if (showLog) LogDialog { showLog = false }
}

/** The settings, group by group, in their order on the screen. */
private enum class SettingsGroup(private val titleRu: String, val icon: String) {
    CORES("Ядра и подключение", "🔌"),
    STATION("Станция", "🛰"),
    WIDGET("Виджет", "🧩"),
    CHART("График", "📈"),
    NOTIFY("Уведомления", "🔔"),
    SOUNDS("Звуки детектов", "🔊"),
    THEME("Внешний вид", "🎨"),
    LANGUAGE("Язык", "🌐"),
    SECURITY("Безопасность", "🔒"),
    TRANSFER("Перенос настроек", "📦"),
    LOG("Журнал", "📝"),
    UPDATE("Обновление", "⬆"),
    ;

    val title: String get() = tr(titleRu)
}

/**
 * `1 ядро`, `2 ядра`, `5 ядер`. English and Spanish have one form and the plural: the many form,
 * translated, is theirs; Ukrainian counts as Russian.
 */
private fun plural(n: Int, one: String, few: String, many: String): String {
    if (I18n.lang == "en" || I18n.lang == "es") return if (n == 1) one else many
    val tens = n % 100
    val ones = n % 10
    return when {
        tens in 11..14 -> many
        ones == 1 -> one
        ones in 2..4 -> few
        else -> many
    }
}

/** One row of an open group: on the group's card, under its header. */
private fun LazyListScope.body(key: Any? = null, content: @Composable () -> Unit) {
    item(key = key) {
        Box(
            modifier = Modifier
                .animateItem()
                .fillMaxWidth()
                .background(Palette.surface)
                .padding(horizontal = 14.dp, vertical = 2.dp),
        ) { content() }
    }
}

/**
 * A group's header: its icon, its name and what it holds in one line. A tap opens or folds it; a
 * dot asks for a look inside.
 */
@Composable
private fun GroupHeader(
    group: SettingsGroup,
    summary: String,
    open: Boolean,
    attention: Boolean,
    modifier: Modifier = Modifier,
    onClick: () -> Unit,
) {
    val shape = if (open) RoundedCornerShape(topStart = 14.dp, topEnd = 14.dp) else RoundedCornerShape(14.dp)
    val turn by animateFloatAsState(if (open) 90f else 0f, label = "group-chevron")
    Row(
        modifier = modifier
            .fillMaxWidth()
            .padding(top = 8.dp)
            .clip(shape)
            .background(Palette.surface)
            .clickable(onClick = onClick)
            .padding(horizontal = 12.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(
            modifier = Modifier
                .size(38.dp)
                .clip(RoundedCornerShape(10.dp))
                .background(if (open) Palette.accent.copy(alpha = 0.22f) else Palette.surfaceHigh),
            contentAlignment = Alignment.Center,
        ) { Text(group.icon, fontSize = 18.sp) }
        Spacer(Modifier.width(12.dp))
        Column(modifier = Modifier.weight(1f)) {
            Text(
                group.title,
                style = MaterialTheme.typography.titleSmall,
                fontWeight = FontWeight.SemiBold,
                color = if (open) Palette.accent else Palette.text,
            )
            Text(
                summary,
                style = MaterialTheme.typography.labelMedium,
                color = if (attention) Palette.red else Palette.textDim,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
        if (attention) {
            Box(
                modifier = Modifier
                    .padding(start = 8.dp)
                    .size(9.dp)
                    .clip(RoundedCornerShape(50))
                    .background(Palette.red),
            )
        }
        // The card's own arrow: a size up and in the accent colour, like every arrow that folds.
        Text(
            "›",
            fontSize = 30.sp,
            lineHeight = 30.sp,
            color = Palette.accent,
            modifier = Modifier
                .padding(start = 10.dp)
                .rotate(turn),
        )
    }
}

/** The rounded bottom of an open group's card. */
@Composable
private fun GroupFooter(modifier: Modifier = Modifier) {
    Box(
        modifier = modifier
            .fillMaxWidth()
            .height(12.dp)
            .clip(RoundedCornerShape(bottomStart = 14.dp, bottomEnd = 14.dp))
            .background(Palette.surface),
    )
}

/** One version of the changelog: its name and its lines. */
private data class Release(val version: String, val lines: List<String>)

/** The app's changelog from its assets, newest version first. */
private fun readChangelog(context: Context): List<Release> = try {
    readAssetText(context, app.moonmobile.text.I18n.changelogName(context))
        .split(Regex("""\n\s*\n"""))
        .mapNotNull { block ->
            val lines = block.trim().lines().filter { it.isNotBlank() }
            if (lines.isEmpty()) null else Release(lines.first().trim(), lines.drop(1))
        }
} catch (e: Exception) {
    emptyList()
}

/** «Что нового?»: fixes and additions version by version, the installed one marked. */
@Composable
private fun ChangesDialog(onClose: () -> Unit) {
    val context = platformContext()
    val releases = remember { readChangelog(context) }
    val installed = remember { "v" + Session.appVersion(context) }
    MoonDialog(
        onDismissRequest = onClose,
        title = { Text(tr("Что нового")) },
        text = {
            LazyColumn(
                modifier = Modifier.heightIn(max = 460.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                if (releases.isNotEmpty()) item { ChangeLegend() }
                items(releases.size) { at ->
                    val release = releases[at]
                    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        Text(
                            release.version + if (release.version == installed) tr(" — установлена") else "",
                            style = MaterialTheme.typography.titleSmall,
                            fontWeight = FontWeight.SemiBold,
                            color = if (release.version == installed) Palette.accent else Palette.text,
                        )
                        for (line in release.lines) ChangeLine(line)
                    }
                }
                if (releases.isEmpty()) item { Text(tr("Список изменений не найден.")) }
            }
        },
        confirmButton = { TextButton(onClick = onClose) { Text(tr("Закрыть")) } },
    )
}

/** Periods the log is exported for. */
private val LOG_PERIODS get() = listOf(
    3_600_000L to tr("последний час"),
    6 * 3_600_000L to tr("6 часов"),
    86_400_000L to tr("сутки"),
    3 * 86_400_000L to tr("3 суток"),
    10 * 86_400_000L to tr("10 суток (всё, что хранится)"),
)

/** A file or a setting with its state and one button. */
@Composable
private fun FileLine(title: String, state: String, action: String, onClick: () -> Unit) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(vertical = 2.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(modifier = Modifier.weight(1f)) {
            Text(title, style = MaterialTheme.typography.bodyMedium, color = Palette.text)
            Text(state, style = MaterialTheme.typography.labelMedium, color = Palette.textDim)
        }
        OutlinedButton(onClick = onClick) { Text(action) }
    }
}

/**
 * Setting, changing or removing the app's password: changing and removing ask for the current
 * one first, and removing it switches the fingerprint and face off too.
 */
@Composable
private fun LockPasswordDialog(mode: String, onClose: () -> Unit) {
    val context = platformContext()
    val scope = rememberCoroutineScope()
    var current by remember { mutableStateOf("") }
    var fresh by remember { mutableStateOf("") }
    var repeat by remember { mutableStateOf("") }
    var error by remember { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(false) }
    val needsCurrent = mode != "set"
    val needsNew = mode != "remove"
    val field: @Composable (String, String, (String) -> Unit) -> Unit = { label, value, onChange ->
        OutlinedTextField(
            value = value,
            onValueChange = {
                onChange(it)
                error = null
            },
            label = { Text(label) },
            singleLine = true,
            visualTransformation = androidx.compose.ui.text.input.PasswordVisualTransformation(),
            keyboardOptions = androidx.compose.foundation.text.KeyboardOptions(
                keyboardType = androidx.compose.ui.text.input.KeyboardType.Password,
            ),
            modifier = Modifier.fillMaxWidth(),
        )
    }
    MoonDialog(
        onDismissRequest = onClose,
        title = {
            Text(
                when (mode) {
                    "set" -> tr("Пароль на вход")
                    "change" -> tr("Сменить пароль на вход")
                    else -> tr("Убрать пароль на вход")
                },
            )
        },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                if (needsCurrent) field(tr("Текущий пароль"), current) { current = it }
                if (needsNew) {
                    field(tr("Новый пароль (от {0} символов)", AppLock.MIN_PASSWORD), fresh) { fresh = it }
                    field(tr("Новый пароль ещё раз"), repeat) { repeat = it }
                }
                if (mode == "remove") {
                    Text(tr("Вход по отпечатку и лицу тоже выключится."), style = MaterialTheme.typography.bodySmall)
                }
                error?.let { Text(it, color = Palette.red, style = MaterialTheme.typography.bodySmall) }
            }
        },
        confirmButton = {
            TextButton(
                enabled = !busy,
                onClick = {
                    if (needsNew && fresh.length < AppLock.MIN_PASSWORD) {
                        error = tr("Не короче {0} символов", AppLock.MIN_PASSWORD)
                        return@TextButton
                    }
                    if (needsNew && fresh != repeat) {
                        error = tr("Пароли не совпадают")
                        return@TextButton
                    }
                    busy = true
                    scope.launch {
                        val ok = !needsCurrent || withContext(Dispatchers.Default) { AppLock.verify(context, current) }
                        if (!ok) {
                            busy = false
                            val wait = AppLock.waitMs(context)
                            error = if (wait > 0L) {
                                tr("Слишком много неверных попыток. Подождите {0} с.", (wait + 999L) / 1000L)
                            } else {
                                tr("Неверный текущий пароль")
                            }
                            return@launch
                        }
                        withContext(Dispatchers.Default) {
                            AppLock.setPassword(context, if (needsNew) fresh else null)
                        }
                        busy = false
                        onClose()
                    }
                },
            ) { Text(if (mode == "remove") tr("Убрать") else tr("Сохранить")) }
        },
        dismissButton = { TextButton(onClick = onClose) { Text(tr("Отмена")) } },
    )
}

/** One sound: its name, a button that plays it, and for the user's own a delete button. */
@Composable
private fun SoundRow(label: String, onPlay: () -> Unit, onDelete: (() -> Unit)?) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(vertical = 1.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(label, color = Palette.text, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
        TextButton(onClick = onPlay) { Text("▶") }
        if (onDelete != null) {
            TextButton(onClick = onDelete) { Text(tr("Удалить"), color = Palette.red) }
        }
    }
}

/** A section heading that folds the list under it: the long list of cores. */
@Composable
private fun FoldHeading(text: String, count: Int, open: Boolean, onToggle: () -> Unit) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(6.dp))
            .clickable(onClick = onToggle)
            .padding(top = 14.dp, bottom = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            text,
            style = MaterialTheme.typography.titleSmall,
            fontWeight = FontWeight.SemiBold,
            color = Palette.textDim,
            modifier = Modifier.weight(1f),
        )
        if (count > 0) {
            Text("$count", style = MaterialTheme.typography.labelLarge, color = Palette.textDim)
            Spacer(Modifier.width(6.dp))
        }
        FoldArrow(open)
    }
}

/**
 * Adding a core by its key: the key goes to the bridge, which connects to the core as the
 * terminal does and writes it into `servers.enc` only once it answered.
 */
@Composable
internal fun AddCoreDialog(snapshot: Snapshot?, onClose: () -> Unit) {
    val scope = rememberCoroutineScope()
    var key by remember { mutableStateOf("") }
    var name by remember { mutableStateOf("") }
    var started by remember { mutableStateOf<Long?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    var sending by remember { mutableStateOf(false) }
    val adding = snapshot?.adding?.takeIf { it.core == started }
    val checking = started != null && (adding == null || adding.state == "checking")
    MoonDialog(
        onDismissRequest = { if (!checking) onClose() },
        title = { Text(tr("Добавить подключение к ядру")) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                if (started == null) {
                    Text(
                        tr("Вставьте ключ ядра из Moonbot — тот же, что вставляют в MoonTerminal. Приложение подключится к ядру и сохранит его в servers.enc, только если ядро ответит."),
                        style = MaterialTheme.typography.labelMedium,
                        color = Palette.textDim,
                    )
                    OutlinedTextField(
                        value = name,
                        onValueChange = { name = it },
                        label = { Text(tr("Название (необязательно)")) },
                        singleLine = true,
                        modifier = Modifier.fillMaxWidth(),
                    )
                    OutlinedTextField(
                        value = key,
                        onValueChange = {
                            key = it
                            error = null
                        },
                        label = { Text(tr("Ключ ядра")) },
                        minLines = 3,
                        maxLines = 6,
                        modifier = Modifier.fillMaxWidth(),
                    )
                    error?.let { Text(it, color = Palette.red, style = MaterialTheme.typography.bodySmall) }
                } else {
                    val title = adding?.name ?: name
                    when (adding?.state) {
                        null, "checking" -> Row(verticalAlignment = Alignment.CenterVertically) {
                            CircularProgressIndicator(modifier = Modifier.size(20.dp), strokeWidth = 2.dp)
                            Spacer(Modifier.width(10.dp))
                            Text(
                                tr("Проверяю соединение с ядром «{0}»…", title) +
                                    adding?.text?.takeIf { it.isNotEmpty() }?.let { "\n$it" }.orEmpty(),
                            )
                        }
                        "saved" -> Text(tr("Ядро «{0}» подключено и сохранено в servers.enc. Оно уже на главном экране.", title))
                        "not_saved" -> Text(
                            tr("Ядро «{0}» подключилось, но записать servers.enc не удалось: {1}. Оно работает до следующего подключения.", title, adding?.text.orEmpty()),
                        )
                        else -> Text(
                            tr("Ядро не ответило за 45 секунд") +
                                adding?.text?.takeIf { it.isNotEmpty() }?.let { ": $it" }.orEmpty() +
                                tr(". Ничего не сохранено: проверьте ключ и что ядро запущено."),
                        )
                    }
                }
            }
        },
        confirmButton = {
            when {
                started == null -> TextButton(
                    enabled = key.isNotBlank() && !sending,
                    onClick = {
                        sending = true
                        scope.launch {
                            val reply = Session.call(
                                JSONObject().put("op", "add_core").put("key", key.trim()).put("name", name.trim()),
                            )
                            sending = false
                            if (reply.ok) {
                                started = reply.json.optLong("core")
                                name = reply.json.optString("name", name)
                            } else {
                                error = when (reply.code) {
                                    "bad_key" -> tr("Это не ключ Moonbot, или в нём нет адреса ядра.")
                                    "exists" -> tr("Ядро с этим ключом уже есть в списке.")
                                    "busy" -> tr("Другое ядро ещё проверяется, подождите.")
                                    "no_servers_file" -> tr("Ядра добавляются в servers.enc: подключитесь с ним.")
                                    else -> Session.describeError(reply)
                                }
                            }
                        }
                    },
                ) { Text(tr("Подтвердить")) }
                !checking -> TextButton(onClick = onClose) { Text(tr("Готово")) }
            }
        },
        dismissButton = {
            if (started == null) TextButton(onClick = onClose) { Text(tr("Отмена")) }
        },
    )
}

/** The colours a core can take in the app, besides the terminal's own. */
private val coreColors = listOf(
    "#e5645f", "#f0a33c", "#e8d341", "#4fc38a", "#3cb4c8", "#4f8ee5",
    "#8f6ae5", "#d95fc0", "#c8c8c8", "#8a8f99",
)

/** One core: its colour, which a tap changes, its restart, its switch, and its removal. */
@Composable
private fun CoreRow(
    core: Core,
    override: AppPrefs.CoreOverride?,
    onRemove: (() -> Unit)?,
    onChange: (AppPrefs.CoreOverride) -> Unit,
) {
    var picking by remember { mutableStateOf(false) }
    var rebooting by remember { mutableStateOf(false) }
    val color = override?.color ?: core.color
    val on = override?.active ?: core.enabled
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(vertical = 2.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(
            modifier = Modifier
                .size(26.dp)
                .clip(RoundedCornerShape(6.dp))
                .background(parseHex(color) ?: Palette.grey)
                .clickable { picking = true },
        )
        Column(
            modifier = Modifier
                .weight(1f)
                .padding(horizontal = 10.dp),
        ) {
            Text(core.name, color = Palette.text, maxLines = 1, overflow = TextOverflow.Ellipsis)
            Text(
                buildString {
                    append(core.exchange.ifEmpty { tr("биржа не известна") })
                    if (core.enabled && !core.active) append(tr(" · выключено в настройках терминала"))
                },
                style = MaterialTheme.typography.labelSmall,
                color = Palette.textDim,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            // A restart under way, step by step, and for a few minutes what it came to.
            val stage = when (core.reboot) {
                "cancelling" -> tr("перезагрузка: стратегии остановлены, снимаю входы…")
                "restarting" -> tr("перезагрузка: жду, пока ядро вернётся…")
                "starting" -> tr("перезагрузка: ядро вернулось, запускаю стратегии…")
                else -> ""
            }
            if (stage.isNotEmpty()) {
                Text(stage, style = MaterialTheme.typography.labelSmall, color = Palette.accent)
            } else if (core.rebootNote.isNotEmpty()) {
                Text(core.rebootNote, style = MaterialTheme.typography.labelSmall, color = Palette.textDim)
            }
        }
        // The restart, to the left of the switch. Dim where it cannot be asked for now; the
        // press then says why.
        if (onRemove != null) {
            Box(
                modifier = Modifier
                    .size(40.dp)
                    .clip(RoundedCornerShape(20.dp))
                    .clickable { rebooting = true },
                contentAlignment = Alignment.Center,
            ) {
                RestartGlyph(if (core.rebootOffered) Palette.accent else Palette.textDim.copy(alpha = 0.5f))
            }
        }
        Switch(
            checked = on,
            onCheckedChange = { onChange((override ?: AppPrefs.CoreOverride()).copy(active = it)) },
            colors = SwitchDefaults.colors(checkedTrackColor = Palette.accent),
        )
        if (onRemove != null) {
            TextButton(onClick = onRemove) { Text("✕", color = Palette.red) }
        }
    }
    if (rebooting) {
        RebootDialog(core) { rebooting = false }
    }
    if (picking) {
        MoonDialog(
            onDismissRequest = { picking = false },
            title = { Text(tr("Цвет: {0}", core.name)) },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    for (row in coreColors.chunked(5)) {
                        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            for (hex in row) {
                                Box(
                                    modifier = Modifier
                                        .size(36.dp)
                                        .clip(RoundedCornerShape(8.dp))
                                        .background(parseHex(hex) ?: Palette.grey)
                                        .clickable {
                                            picking = false
                                            onChange((override ?: AppPrefs.CoreOverride()).copy(color = hex))
                                        },
                                )
                            }
                        }
                    }
                }
            },
            confirmButton = {
                TextButton(onClick = {
                    picking = false
                    onChange((override ?: AppPrefs.CoreOverride()).copy(color = null))
                }) { Text(tr("Как в терминале")) }
            },
            dismissButton = { TextButton(onClick = { picking = false }) { Text(tr("Отмена")) } },
        )
    }
}

/** A round arrow: restart. Drawn, as the fold arrow is, so it looks the same on every phone. */
@Composable
private fun RestartGlyph(color: Color) {
    androidx.compose.foundation.Canvas(Modifier.size(20.dp)) {
        val stroke = size.width * 0.11f
        val head = size.width * 0.30f
        val radius = size.width / 2 - head / 2
        val centre = androidx.compose.ui.geometry.Offset(size.width / 2, size.height / 2)
        // Most of a circle, clockwise from the upper right round to the top; angles in degrees
        // from three o'clock, clockwise.
        val from = -40f
        val sweep = 290f
        drawArc(
            color = color,
            startAngle = from,
            sweepAngle = sweep,
            useCenter = false,
            topLeft = androidx.compose.ui.geometry.Offset(centre.x - radius, centre.y - radius),
            size = androidx.compose.ui.geometry.Size(radius * 2, radius * 2),
            style = androidx.compose.ui.graphics.drawscope.Stroke(width = stroke, cap = androidx.compose.ui.graphics.StrokeCap.Round),
        )
        // The head at the arc's end, pointing the way the arc runs.
        val end = (from + sweep) * kotlin.math.PI / 180.0
        val outX = kotlin.math.cos(end).toFloat()
        val outY = kotlin.math.sin(end).toFloat()
        val alongX = -outY
        val alongY = outX
        val atX = centre.x + radius * outX
        val atY = centre.y + radius * outY
        val arrow = androidx.compose.ui.graphics.Path().apply {
            moveTo(atX + alongX * head * 0.75f, atY + alongY * head * 0.75f)
            lineTo(atX - alongX * head * 0.25f + outX * head * 0.6f, atY - alongY * head * 0.25f + outY * head * 0.6f)
            lineTo(atX - alongX * head * 0.25f - outX * head * 0.6f, atY - alongY * head * 0.25f - outY * head * 0.6f)
            close()
        }
        drawPath(arrow, color)
    }
}

/**
 * Restarting a core's process: says what will be done, in order, and asks. Where the restart
 * cannot be asked for now, says why instead.
 */
@Composable
private fun RebootDialog(core: Core, onClose: () -> Unit) {
    val scope = rememberCoroutineScope()
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    val refusal = when {
        core.reboot.isNotEmpty() -> tr("Ядро уже перезагружается.")
        core.status != "ready" -> tr("Ядро сейчас не подключено: перезагрузить его отсюда нельзя.")
        !core.rebootOffered ->
            tr("Эта сборка ядра не перезапускается по запросу: нужен MoonBot 7.73 N10 или новее.")
        else -> null
    }
    MoonDialog(
        onDismissRequest = onClose,
        title = { Text(tr("Перезагрузить ядро «{0}»?", core.name)) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                if (refusal != null) {
                    Text(refusal)
                } else {
                    Text(
                        tr("Приложение по порядку:\n1. остановит стратегии;\n2. снимет неисполненные входы. Позиции и их ордера на выход останутся;\n3. перезапустит ядро;\n4. когда ядро вернётся, снова запустит стратегии, если они работали."),
                    )
                    Text(
                        tr("Сейчас у ядра: ордеров {0}, из них позиций {1}. Обычно это занимает несколько минут. Если ядро не вернётся за 11 минут, стратегии останутся остановленными.", core.orders, core.positions),
                        style = MaterialTheme.typography.bodySmall,
                        color = Palette.textDim,
                    )
                }
                error?.let { Text(it, color = Palette.red, style = MaterialTheme.typography.bodySmall) }
            }
        },
        confirmButton = {
            if (refusal == null) {
                TextButton(
                    enabled = !busy,
                    onClick = {
                        busy = true
                        scope.launch {
                            val reply = Session.call(JSONObject().put("op", "core_reboot").put("core", core.id))
                            busy = false
                            if (reply.ok) onClose() else error = Session.describeError(reply)
                        }
                    },
                ) { Text(tr("Перезагрузить"), color = Palette.red) }
            }
        },
        dismissButton = { TextButton(onClick = onClose) { Text(if (refusal == null) tr("Отмена") else tr("Понятно")) } },
    )
}

/** `#rrggbb` as a colour. */
internal fun parseHex(text: String): Color? {
    val hex = text.trim().removePrefix("#")
    if (hex.length != 6) return null
    val value = hex.toLongOrNull(16) ?: return null
    return Color(0xFF000000 or value)
}

/** Writes the two files into a folder the user picked; a line saying what came of it. */
private fun exportToFolder(context: Context, tree: PickedFolder): String {
    val export = Session.exportFiles(context).getOrElse { return it.message ?: tr("Не удалось экспортировать") }
    return try {
        val files = listOf(
            "servers.enc" to readFileBytes(export.serversPath),
            "settings.toml" to export.settings.encodeToByteArray(),
        )
        for ((name, bytes) in files) {
            writeIntoFolder(context, tree, name, bytes, "application/octet-stream")?.let { return it }
        }
        tr("Сохранено: servers.enc и settings.toml")
    } catch (e: Exception) {
        tr("Не удалось сохранить: {0}", e.message)
    }
}

/** Hands the two files to an app of the user's choice; a line only when it failed. */
private fun shareExport(context: Context): String? {
    val export = Session.exportFiles(context).getOrElse { return it.message ?: tr("Не удалось экспортировать") }
    return try {
        val dir = Platform.cacheRoot(context) + "/export"
        Platform.mkdirs(dir)
        val servers = "$dir/servers.enc"
        val settings = "$dir/settings.toml"
        writeFileBytes(servers, readFileBytes(export.serversPath))
        writeFileText(settings, export.settings)
        shareFiles(context, listOf(servers, settings), "application/octet-stream", tr("Настройки MoonMobile"))
    } catch (e: Exception) {
        tr("Не удалось отправить: {0}", e.message)
    }
}

private fun Set<String>.toggled(key: String, on: Boolean): Set<String> = if (on) this + key else this - key

/** The exchange a core trades on as the push section groups strategies: `Binance Futures`. */
private fun exchangeGroupTitle(core: Core): String {
    val kind = when (core.kind) {
        "spot" -> " Spot"
        "futures", "quarterly" -> " Futures"
        else -> ""
    }
    return exchangeTitle(core) + kind
}

/**
 * An exchange in the push section's strategy list: a tap opens or folds its strategies, the box
 * ticks or clears all of them at once.
 */
@Composable
private fun ExchangeGroupRow(
    title: String,
    brand: String,
    chosen: Int,
    total: Int,
    open: Boolean,
    onOpen: () -> Unit,
    onAll: (Boolean) -> Unit,
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(start = 24.dp, top = 2.dp)
            .clip(RoundedCornerShape(8.dp))
            .background(Palette.surfaceHigh)
            .clickable(onClick = onOpen)
            .padding(start = 10.dp, end = 2.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        FoldArrow(open)
        brandLogo(brand)?.let { logo ->
            Image(
                painter = imagePainter(logo),
                contentDescription = null,
                modifier = Modifier.size(18.dp).clip(RoundedCornerShape(3.dp)),
            )
            Spacer(Modifier.width(8.dp))
        }
        Column(modifier = Modifier.weight(1f).padding(vertical = 8.dp)) {
            Text(title, color = Palette.text, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
            Text(
                if (total == 0) tr("стратегий пока нет") else tr("выбрано {0} из {1}", chosen, total),
                style = MaterialTheme.typography.labelMedium,
                color = if (chosen > 0) Palette.accent else Palette.textDim,
            )
        }
        Checkbox(
            checked = total > 0 && chosen == total,
            onCheckedChange = { onAll(it) },
            enabled = total > 0,
            colors = CheckboxDefaults.colors(checkedColor = Palette.accent),
        )
    }
}

@Composable
private fun Heading(text: String) {
    Text(
        text,
        style = MaterialTheme.typography.titleSmall,
        fontWeight = FontWeight.SemiBold,
        color = Palette.textDim,
        modifier = Modifier.padding(top = 14.dp, bottom = 4.dp),
    )
}

/** A smaller heading inside a section. */
/**
 * The interface's scale against a phone's: − and + step through [uiScaleSteps]; the tick below
 * goes back to the scale picked by the screen.
 */
@Composable
private fun ScaleRow(chosen: Float?, auto: Float, onChange: (Float?) -> Unit) {
    val current = chosen ?: auto
    val smaller = uiScaleSteps.lastOrNull { it < current - 0.01f }
    val larger = uiScaleSteps.firstOrNull { it > current + 0.01f }
    Column {
        Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.fillMaxWidth()) {
            OutlinedButton(onClick = { smaller?.let(onChange) }, enabled = smaller != null) { Text("−") }
            Text(
                percent(current),
                style = MaterialTheme.typography.titleMedium,
                textAlign = TextAlign.Center,
                modifier = Modifier.weight(1f),
            )
            OutlinedButton(onClick = { larger?.let(onChange) }, enabled = larger != null) { Text("+") }
        }
        Choice(tr("Подбирать по экрану ({0})", percent(auto)), selected = chosen == null) { onChange(null) }
    }
}

/**
 * The home-screen widget: how to place it, and when its day starts over — the day's trades are
 * counted from this time to the same time next day.
 */
@Composable
private fun WidgetSettings() {
    val context = platformContext()
    var minutes by remember { mutableStateOf(WidgetFeed.dayEndMinutes(context)) }
    val set: (Int) -> Unit = { next ->
        minutes = (next + 1440) % 1440
        WidgetFeed.setDayEndMinutes(context, minutes)
    }
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Text(HomeWidget.howToPlace, style = MaterialTheme.typography.labelMedium, color = Palette.textDim)
        val status = remember { HomeWidget.status() }
        if (status != null) {
            Text(status, style = MaterialTheme.typography.labelMedium, color = Palette.textDim)
        }
        Text(tr("Сутки для сделок начинаются в"), style = MaterialTheme.typography.bodyMedium)
        Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.fillMaxWidth()) {
            OutlinedButton(onClick = { set(minutes - 30) }) { Text(tr("−30 мин")) }
            Text(
                clockText(minutes),
                style = MaterialTheme.typography.titleMedium,
                textAlign = TextAlign.Center,
                modifier = Modifier.weight(1f),
            )
            OutlinedButton(onClick = { set(minutes + 30) }) { Text(tr("+30 мин")) }
        }
    }
}

/** `07:30` for 450 minutes. */
private fun clockText(minutes: Int): String {
    val h = minutes / 60
    val m = minutes % 60
    return "${if (h < 10) "0" else ""}$h:${if (m < 10) "0" else ""}$m"
}

/** `130%` for 1.3. */
private fun percent(scale: Float): String = "${(scale * 100).roundToInt()}%"

@Composable
private fun SubHeading(text: String) {
    Text(
        text,
        style = MaterialTheme.typography.labelLarge,
        color = Palette.textDim,
        modifier = Modifier.padding(top = 10.dp, bottom = 2.dp),
    )
}

/** How the app is connected now, said so it is seen at once: a dot and the words, in the accent. */
@Composable
private fun RoadMark(text: String) {
    Text(
        "● $text",
        style = MaterialTheme.typography.titleSmall,
        fontWeight = FontWeight.SemiBold,
        color = Palette.accent,
        modifier = Modifier.padding(bottom = 4.dp),
    )
}

@Composable
private fun Note(text: String, indent: Boolean = false) {
    Text(
        text,
        style = MaterialTheme.typography.labelMedium,
        color = Palette.textDim,
        modifier = Modifier.padding(start = if (indent) 56.dp else 0.dp, bottom = 4.dp),
    )
}

@Composable
private fun Check(
    label: String,
    checked: Boolean,
    enabled: Boolean = true,
    hint: String? = null,
    indent: Boolean = false,
    deep: Boolean = false,
    onChange: (Boolean) -> Unit,
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(6.dp))
            .clickable(enabled = enabled) { onChange(!checked) }
            .padding(start = if (deep) 40.dp else if (indent) 24.dp else 0.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Checkbox(
            checked = checked,
            onCheckedChange = { onChange(it) },
            enabled = enabled,
            colors = CheckboxDefaults.colors(checkedColor = Palette.accent),
        )
        Column {
            Text(
                label,
                color = if (enabled) Palette.text else Palette.textDim,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
            )
            if (hint != null) {
                Text(hint, style = MaterialTheme.typography.labelSmall, color = Palette.textDim)
            }
        }
    }
}

/** The chart's background on one theme: a caption and the choices beside each other. */
@Composable
private fun BackgroundSteps(title: String, choices: List<Pair<String, String>>, selected: String, onPick: (String) -> Unit) {
    Column(modifier = Modifier.padding(top = 4.dp, bottom = 4.dp)) {
        Text(title, style = MaterialTheme.typography.labelMedium, color = Palette.textDim)
        Spacer(Modifier.height(4.dp))
        Steps(choices.map { it.second }, choices.indexOfFirst { it.first == selected }) { onPick(choices[it].first) }
    }
}

/** A row of steps to pick one of, as the grid's brightness: the picked one lit. */
@Composable
private fun Steps(titles: List<String>, selected: Int, onPick: (Int) -> Unit) {
    Row(horizontalArrangement = Arrangement.spacedBy(6.dp), modifier = Modifier.fillMaxWidth()) {
        titles.forEachIndexed { index, title ->
            val on = index == selected
            val shape = RoundedCornerShape(6.dp)
            Box(
                contentAlignment = Alignment.Center,
                modifier = Modifier
                    .weight(1f)
                    .height(32.dp)
                    .clip(shape)
                    .background(if (on) Palette.accent.copy(alpha = 0.22f) else Palette.surfaceHigh)
                    .border(1.dp, if (on) Palette.accent else Palette.outline, shape)
                    .clickable { onPick(index) },
            ) {
                Text(
                    title,
                    fontSize = 12.sp,
                    maxLines = 1,
                    color = if (on) Palette.accent else Palette.text,
                    fontWeight = if (on) FontWeight.SemiBold else FontWeight.Normal,
                )
            }
        }
    }
}

@Composable
private fun Choice(
    label: String,
    selected: Boolean,
    enabled: Boolean = true,
    indent: Boolean = false,
    onClick: () -> Unit,
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(6.dp))
            .clickable(enabled = enabled, onClick = onClick)
            .padding(start = if (indent) 24.dp else 0.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        RadioButton(
            selected = selected,
            onClick = onClick,
            enabled = enabled,
            colors = RadioButtonDefaults.colors(selectedColor = Palette.accent),
        )
        Text(label, color = if (enabled) Palette.text else Palette.textDim)
    }
}

/**
 * Remove one core. Connected directly: out of the phone's `servers.enc`, and off the station too
 * when asked (found there by its key). Through the station: off the station, whose gateway then
 * restarts without it. MoonTerminal's own files on the computer are not touched either way.
 */
@Composable
private fun RemoveCoreDialog(core: Core, viaStation: Boolean, onDone: (String?) -> Unit) {
    val context = platformContext()
    val scope = rememberCoroutineScope()
    val station = StationClient.saved(context)
    var alsoStation by remember { mutableStateOf(false) }
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    MoonDialog(
        onDismissRequest = { if (!busy) onDone(null) },
        title = { Text(if (viaStation) tr("Удалить ядро со станции?") else tr("Удалить ядро из приложения?")) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(
                    if (viaStation) {
                        tr("«{0}» будет удалено со станции вместе с его ключом: станция, её бот и приложение перестанут к нему подключаться. Само ядро и MoonTerminal на компьютере не меняются.", core.name)
                    } else {
                        tr("«{0}» будет удалено из списка ядер на телефоне вместе с его ключом. Само ядро и MoonTerminal на компьютере не меняются. Вернуть — добавить ядро по ключу заново.", core.name)
                    },
                )
                if (!viaStation && station != null) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Checkbox(
                            checked = alsoStation,
                            onCheckedChange = { alsoStation = it },
                            enabled = !busy,
                            colors = CheckboxDefaults.colors(checkedColor = Palette.accent),
                        )
                        Text(tr("Удалить и со станции {0}", station.text), style = MaterialTheme.typography.bodyMedium)
                    }
                }
                if (busy) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        CircularProgressIndicator(modifier = Modifier.size(16.dp), strokeWidth = 2.dp, color = Palette.accent)
                        Spacer(Modifier.width(8.dp))
                        Text(tr("Удаляю…"), style = MaterialTheme.typography.labelMedium, color = Palette.textDim)
                    }
                }
                error?.let { Text(it, color = Palette.red, style = MaterialTheme.typography.bodySmall) }
            }
        },
        confirmButton = {
            TextButton(
                enabled = !busy,
                onClick = {
                    busy = true
                    error = null
                    scope.launch {
                        val problem = removeCore(context, core, viaStation, if (alsoStation) station else null)
                        busy = false
                        if (problem == null) onDone(tr("Ядро «{0}» удалено.", core.name)) else error = problem
                    }
                },
            ) { Text(tr("Удалить"), color = Palette.red) }
        },
        dismissButton = { TextButton(enabled = !busy, onClick = { onDone(null) }) { Text(tr("Отмена")) } },
    )
}

/** Remove [core]; the error, or null once it is gone. */
private suspend fun removeCore(
    context: app.moonmobile.platform.PlatformContext,
    core: Core,
    viaStation: Boolean,
    station: StationClient.Address?,
): String? {
    if (viaStation) {
        val address = StationClient.saved(context) ?: return tr("Станция не настроена на этом телефоне.")
        StationClient.ensureKey(context)?.let { return it }
        StationClient.runJob {
            StationClient.start("station_remove_cores", address) {
                put("uids", app.moonmobile.json.JSONArray().put(core.id))
            }
        }?.let { return it }
    } else {
        if (station != null) {
            StationClient.ensureKey(context)?.let { return it }
            StationClient.runJob { StationClient.start("station_drop_core", station) { put("core", core.id) } }
                ?.let { return tr("Со станции не удалилось: {0}", it) }
        }
        val reply = Session.call(JSONObject().put("op", "remove_core").put("core", core.id))
        if (!reply.ok) return Session.describeError(reply)
    }
    AppPrefs.setCoreOverrides(context, AppPrefs.coreOverrides(context) - core.id)
    return null
}
