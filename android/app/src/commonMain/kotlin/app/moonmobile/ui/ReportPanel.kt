package app.moonmobile.ui

import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.text.TextStyle
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import app.moonmobile.core.AppPrefs
import app.moonmobile.core.Core
import app.moonmobile.core.Session
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import app.moonmobile.json.JSONArray
import app.moonmobile.json.JSONObject
import app.moonmobile.text.fmt
import app.moonmobile.text.DateFormat
import app.moonmobile.text.nowMs
import app.moonmobile.text.localDayStart
import app.moonmobile.text.tr

/** One closed trade of the report. */
internal data class ReportRow(
    val core: Long,
    val coin: String,
    val market: String,
    val strategy: String,
    val short: Boolean,
    val leverage: Double?,
    val openMs: Long?,
    val closeMs: Long?,
    val buy: Double?,
    val sell: Double?,
    val pct: Double?,
    val usdt: Double?,
    val native: Double?,
    val currency: String,
    val volume: Double?,
    val reason: String,
    /** What the trade went in with, in [currency]; with [native] it gives what it came out with. */
    val spent: Double? = null,
    /**
     * A funding payment, not a trade: money paid or received for holding a position. The core
     * files it without a strategy, as if placed by hand; [position] names the strategy of the
     * position it was paid on, when the report holds that trade.
     */
    val funding: Boolean = false,
    val position: String? = null,
    /** The row's key in the list, unique: set by [withKeys]. */
    val key: String = "",
)

/** The figures over the whole period. */
internal data class ReportTotals(
    val trades: Long,
    val wins: Long,
    val losses: Long,
    val winrate: Double?,
    val pf: String,
    val grossWin: Double?,
    val grossLoss: Double?,
    val profit: Double?,
    val pctAvg: Double?,
    val volume: Double?,
    val maxWin: Double?,
    val maxLoss: Double?,
    val unvalued: Long,
)

/** Periods the report is read for, by close time. */
private enum class ReportPeriod(private val titleRu: String) {
    TODAY("Сегодня"),
    YESTERDAY("Вчера"),
    DAY("24 ч"),
    WEEK("7 дней"),
    MONTH("30 дней"),
    YEAR("Год"),
    ;

    val title: String get() = tr(titleRu)
}

private fun periodStart(period: ReportPeriod, now: Long): Long = when (period) {
    ReportPeriod.TODAY -> localDayStart(now)
    ReportPeriod.YESTERDAY -> localDayStart(localDayStart(now) - 1L)
    ReportPeriod.DAY -> now - 86_400_000L
    ReportPeriod.WEEK -> now - 7 * 86_400_000L
    ReportPeriod.MONTH -> now - 30 * 86_400_000L
    ReportPeriod.YEAR -> now - 365 * 86_400_000L
}

private fun JSONObject.num(key: String): Double? =
    if (isNull(key) || !has(key)) null else optDouble(key).takeIf { !it.isNaN() }

private fun JSONArray.num(at: Int): Double? =
    if (isNull(at)) null else optDouble(at).takeIf { !it.isNaN() }

internal fun parseRows(json: JSONObject): List<ReportRow> {
    val columns = json.optJSONArray("columns") ?: return emptyList()
    val index = (0 until columns.length()).associateBy { columns.optString(it) }
    val rows = json.optJSONArray("rows") ?: return emptyList()
    return (0 until rows.length()).mapNotNull { r ->
        val row = rows.optJSONArray(r) ?: return@mapNotNull null
        fun text(name: String) = index[name]?.let { if (row.isNull(it)) "" else row.optString(it) }.orEmpty()
        fun number(name: String) = index[name]?.let { row.num(it) }
        ReportRow(
            core = text("core").toLongOrNull() ?: 0L,
            coin = text("coin"),
            market = text("market"),
            strategy = text("strategy_name"),
            short = text("side") == "short",
            leverage = number("lev"),
            openMs = number("open_utc_ms")?.toLong(),
            closeMs = number("close_utc_ms")?.toLong(),
            buy = number("buyprice"),
            sell = number("sellprice"),
            pct = number("profit_pct"),
            usdt = number("profit_usdt"),
            native = number("profit_native"),
            currency = text("currency"),
            volume = number("volume_usdt"),
            reason = text("sellreason").ifEmpty { text("reason") },
            spent = number("spent_native"),
            funding = text("reason") == "funding",
            position = text("position_strategy").ifEmpty { null },
        )
    }
}

internal fun profitFactor(gain: Double?, loss: Double?): String {
    if (gain == null || loss == null || !gain.isFinite() || !loss.isFinite()) return "—"
    if (loss == 0.0) return if (gain > 0.0) "∞" else "—"
    return fmt("%.2f", gain / kotlin.math.abs(loss))
}

private fun parseTotals(json: JSONObject?): ReportTotals? {
    json ?: return null
    return ReportTotals(
        trades = json.optLong("trades"),
        pf = profitFactor(json.num("gross_win_usdt"), json.num("gross_loss_usdt")),
        grossWin = json.num("gross_win_usdt"),
        grossLoss = json.num("gross_loss_usdt"),
        wins = json.optLong("wins"),
        losses = json.optLong("losses"),
        winrate = json.num("winrate_pct"),
        profit = json.num("profit_usdt_sum"),
        pctAvg = json.num("profit_pct_avg"),
        volume = json.num("volume_usdt"),
        maxWin = json.num("max_win_usdt"),
        maxLoss = json.num("max_loss_usdt"),
        unvalued = json.optLong("unvalued"),
    )
}

/**
 * The rows with a key each, unique even where two trades read alike (parts of one position sold
 * at the same moment): the second of a kind gets a number. Earlier rows keep their keys when a
 * page is added below them.
 */
internal fun withKeys(rows: List<ReportRow>): List<ReportRow> {
    val seen = HashMap<String, Int>()
    return rows.map { row ->
        val base = "${row.core}:${row.closeMs}:${row.openMs}:${row.coin}:${row.buy}"
        val count = seen[base] ?: 0
        seen[base] = count + 1
        row.copy(key = if (count == 0) base else "$base#$count")
    }
}

/** `+4.00$`, `-12.50$`, `+1.2K$`. */
internal fun dealMoney(value: Double): String {
    val sign = if (value < 0) "-" else "+"
    val abs = kotlin.math.abs(value)
    val text = when {
        abs >= 1_000_000 -> fmt("%.2fM", abs / 1_000_000)
        abs >= 10_000 -> fmt("%.1fK", abs / 1_000)
        else -> fmt("%.2f", abs)
    }
    return "$sign$text$"
}

/** A coin without its quote: `SHAZUSDT` → `SHAZ`. */
internal fun bareCoin(coin: String): String {
    val upper = coin.uppercase()
    for (quote in listOf("USDT", "USDC", "FDUSD", "BUSD", "USD")) {
        if (upper.length > quote.length && upper.endsWith(quote)) return coin.dropLast(quote.length)
    }
    return coin
}

private val timeFormat = DateFormat("dd.MM HH:mm")

/**
 * The cores' report as MoonTerminal keeps it: closed trades of the period, newest first, with the
 * period's totals. A tap on a trade opens its chart. Fills the chart's area, or the main screen's
 * «Отчёты» tab: there [current] is null (no chart to narrow to) and [onClose] is null while the
 * tab bar is on screen (nothing to close).
 */
@OptIn(androidx.compose.material3.ExperimentalMaterial3Api::class)
@Composable
internal fun ReportPanel(
    cores: List<Core>,
    current: Pair<Long, String>?,
    onPick: (Long, String) -> Unit,
    onClose: (() -> Unit)?,
    modifier: Modifier = Modifier,
) {
    val context = platformContext()
    val scope = rememberCoroutineScope()
    val byId = remember(cores) { cores.associateBy { it.id } }
    var period by remember {
        mutableStateOf(
            ReportPeriod.entries.firstOrNull { it.name == AppPrefs.text(context, "report_period", "") } ?: ReportPeriod.TODAY,
        )
    }
    var custom by remember { mutableStateOf<Pair<Long, Long>?>(null) }
    var chooseDates by remember { mutableStateOf(false) }
    fun dates(): String = custom?.let { (start, end) ->
        val f = DateFormat("dd.MM.yy")
        f.format(start) + " – " + f.format(end - 1)
    } ?: tr("Период")
    if (chooseDates) {
        val picker = androidx.compose.material3.rememberDateRangePickerState()
        androidx.compose.material3.DatePickerDialog(
            onDismissRequest = { chooseDates = false },
            confirmButton = {
                TextButton(enabled = picker.selectedEndDateMillis != null, onClick = {
                    // Picker dates are UTC midnights. Convert each boundary separately for DST.
                    fun midnight(day: Long): Long {
                        val guess = day - app.moonmobile.text.localOffsetMs(day)
                        return day - app.moonmobile.text.localOffsetMs(guess)
                    }
                    val from = picker.selectedStartDateMillis
                    val to = picker.selectedEndDateMillis
                    if (from != null && to != null) custom = midnight(from) to midnight(to + 86400000L)
                    chooseDates = false
                }) { Text("OK") }
            },
            dismissButton = { TextButton(onClick = { chooseDates = false }) { Text("✕") } },
        ) {
            androidx.compose.material3.DateRangePicker(state = picker, title = null, headline = null,
                modifier = Modifier.height(420.dp))
        }
    }
    // Every core, or the open chart's core alone.
    var chartCoreOnly by remember { mutableStateOf(AppPrefs.flag(context, "report_chart_core", false)) }
    // The exchanges ticked in «Биржи»: none is every exchange.
    val exchanges = remember(cores) {
        cores.map { it.brand.ifBlank { it.exchange.lowercase() } to exchangeTitle(it) }
            .filter { it.first.isNotBlank() }
            .distinctBy { it.first }
            .sortedBy { it.second }
    }
    var brands by remember {
        mutableStateOf(
            AppPrefs.text(context, "report_exchanges", "").split(",").filter { it.isNotBlank() }.toSet(),
        )
    }
    var choosingExchange by remember { mutableStateOf(false) }
    // Ticked exchanges no core has any more count for nothing; with none left, every exchange.
    val shownBrands = brands.intersect(exchanges.map { it.first }.toSet())
    val exchangeCores = remember(cores, shownBrands) {
        if (shownBrands.isEmpty()) {
            emptyList()
        } else {
            cores.filter { it.brand.ifBlank { it.exchange.lowercase() } in shownBrands }.map { it.id }
        }
    }
    var rows by remember { mutableStateOf<List<ReportRow>>(emptyList()) }
    var totals by remember { mutableStateOf<ReportTotals?>(null) }
    var hasMore by remember { mutableStateOf(false) }
    // Where the next page starts, as the report says: it leaves some rows out of a page (funding
    // another core of the same account filed too), so the rows on screen do not count it.
    var nextOffset by remember { mutableStateOf(0) }
    var error by remember { mutableStateOf<String?>(null) }
    var loading by remember { mutableStateOf(true) }
    var reload by remember { mutableIntStateOf(0) }
    // Narrowing as in MoonTerminal's report: part of a coin's name, and one strategy.
    var coinInput by remember { mutableStateOf("") }
    var coin by remember { mutableStateOf("") }
    var strategy by remember { mutableStateOf("") }
    var strategies by remember { mutableStateOf<List<StrategyChoice>>(emptyList()) }
    var choosingStrategy by remember { mutableStateOf(false) }
    var exporting by remember { mutableStateOf(false) }
    var exportNote by remember { mutableStateOf<String?>(null) }
    // The cores' emulator trades, which the report leaves out unless asked.
    var emulator by remember { mutableStateOf(AppPrefs.flag(context, "report_emulator", false)) }
    // What the replica says about an empty period: its newest trade, the month's count.
    var emptyHint by remember { mutableStateOf<JSONObject?>(null) }
    LaunchedEffect(coinInput) {
        delay(600)
        coin = coinInput.trim()
    }

    fun request(offset: Int, limit: Int): JSONObject {
        val now = nowMs()
        val request = JSONObject()
            .put("op", "report")
            .put("from_ms", custom?.first ?: periodStart(period, now))
            .put("to_ms", custom?.second ?: if (period == ReportPeriod.YESTERDAY) localDayStart(now) else now + 60_000)
            .put("offset", offset)
            .put("limit", limit)
            .put("coin", coin)
            .put("strategy", strategy)
            .put("emulator", emulator)
        val chartCore = current?.first
        if (chartCoreOnly && chartCore != null) {
            request.put("cores", JSONArray().put(chartCore))
        } else if (exchangeCores.isNotEmpty()) {
            request.put("cores", JSONArray().apply { exchangeCores.forEach { put(it) } })
        }
        return request
    }

    suspend fun read(offset: Int): Boolean {
        val reply = Session.call(request(offset, 200))
        if (!reply.ok) {
            error = Session.describeError(reply)
            return false
        }
        error = null
        val page = parseRows(reply.json)
        rows = withKeys(if (offset == 0) page else rows + page)
        totals = parseTotals(reply.json.optJSONObject("totals"))
        hasMore = reply.json.optBoolean("has_more", false)
        nextOffset = reply.json.optInt("next_offset", rows.size)
        reply.json.optJSONArray("strategies")?.let { strategies = parseStrategies(it) }
        if (offset == 0) emptyHint = reply.json.optJSONObject("empty_hint")
        return true
    }

    LaunchedEffect(period, custom, current?.first, chartCoreOnly, reload, coin, strategy, emulator, exchangeCores) {
        loading = true
        read(0)
        loading = false
        // New trades come in while the report is open.
        while (true) {
            delay(15_000)
            if (rows.size <= 200) read(0)
        }
    }

    val shape = RoundedCornerShape(8.dp)
    // On its side the panel has room for a trade's prices and amounts; upright it has not.
    var wide by remember { mutableStateOf(false) }
    val wideFrom = with(LocalDensity.current) { WIDE_ROW_FROM.toPx() }
    Column(
        modifier = modifier
            .onSizeChanged { wide = it.width > it.height && it.width >= wideFrom }
            .clip(shape)
            .background(Palette.chartPanelHead.copy(alpha = 0.98f))
            .border(1.dp, Palette.chartEdge, shape),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(start = 10.dp, end = 4.dp, top = 2.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(tr("Отчёт"), fontWeight = FontWeight.Bold, fontSize = 14.sp, color = Palette.chartStrong)
            Spacer(Modifier.width(10.dp))
            Row(
                modifier = Modifier
                    .weight(1f)
                    .horizontalScroll(rememberScrollState()),
                horizontalArrangement = Arrangement.spacedBy(4.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                for (p in ReportPeriod.entries) {
                    Chip(p.title, selected = custom == null && p == period) {
                        custom = null
                        period = p
                        AppPrefs.setText(context, "report_period", p.name)
                    }
                }
                Chip(dates(), selected = custom != null) { chooseDates = true }
                if (current != null) {
                    Spacer(Modifier.width(6.dp))
                    Chip(
                        if (chartCoreOnly) tr("Ядро графика") else tr("Все ядра"),
                        selected = chartCoreOnly,
                    ) {
                        chartCoreOnly = !chartCoreOnly
                        AppPrefs.setFlag(context, "report_chart_core", chartCoreOnly)
                    }
                }
            }
            if (loading) {
                CircularProgressIndicator(modifier = Modifier.size(14.dp), strokeWidth = 2.dp, color = Palette.accent)
            }
            if (onClose != null) {
                TextButton(onClick = onClose) { Text("✕", color = Palette.chartLabel) }
            } else {
                Spacer(Modifier.width(10.dp))
            }
        }
        // Narrowing and export: on a narrow screen (upright) the filters scroll sideways and
        // «Выгрузить» stays at the right.
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 10.dp, vertical = 2.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Row(
                modifier = Modifier
                    .weight(1f)
                    .horizontalScroll(rememberScrollState()),
                horizontalArrangement = Arrangement.spacedBy(6.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                CoinField(coinInput) { coinInput = it }
                // The chart's core alone already names one exchange.
                if (!(chartCoreOnly && current != null) && exchanges.size > 1) {
                    Box {
                        Chip(
                            when (shownBrands.size) {
                                0 -> tr("Биржи: все ▾")
                                1 -> tr("Биржа: {0} ▾", exchanges.first { it.first in shownBrands }.second)
                                else -> tr("Биржи: {0} ▾", shownBrands.size)
                            },
                            selected = shownBrands.isNotEmpty(),
                        ) { choosingExchange = true }
                        ExchangeMenu(choosingExchange, { choosingExchange = false }, exchanges, shownBrands) { chosen ->
                            brands = chosen
                            // A strategy of another exchange's core would leave the list empty.
                            strategy = ""
                            AppPrefs.setText(context, "report_exchanges", chosen.joinToString(","))
                        }
                    }
                }
                Box {
                    Chip(
                        if (strategy.isEmpty()) tr("Стратегия: все ▾") else tr("Стратегия: {0} ▾", strategyTitle(strategy, byId, many = true)),
                        selected = strategy.isNotEmpty(),
                    ) { choosingStrategy = true }
                    MoonMenu(expanded = choosingStrategy, onDismissRequest = { choosingStrategy = false }) {
                        DropdownMenuItem(
                            text = { Text(tr("Все стратегии")) },
                            onClick = {
                                strategy = ""
                                choosingStrategy = false
                            },
                        )
                        for (choice in strategies) {
                            DropdownMenuItem(
                                text = {
                                    Text(
                                        (if (choice.name.isEmpty()) tr("ручные") else strategyTitle(choice.name, byId, many = true)) +
                                            // Funding is money, not trades: no count.
                                            (if (isFundingChoice(choice.name)) "" else " · ${choice.trades}") +
                                            (choice.profit?.let { " · ${dealMoney(it)}" } ?: "") +
                                            (if (choice.trades > 0) " · PF ${choice.pf}" else "") +
                                            (choice.win?.let { " · WR " + fmt("%.0f%%", it) } ?: ""),
                                    )
                                },
                                onClick = {
                                    strategy = choice.name
                                    choosingStrategy = false
                                },
                            )
                        }
                    }
                }
                Chip(tr("Эмулятор"), selected = emulator) {
                    emulator = !emulator
                    AppPrefs.setFlag(context, "report_emulator", emulator)
                }
            }
            Spacer(Modifier.width(6.dp))
            Chip(tr("Выгрузить"), selected = false) { exporting = true }
        }
        exportNote?.let {
            Text(it, color = Palette.chartLabel, fontSize = 11.sp, modifier = Modifier.padding(horizontal = 10.dp))
        }
        // Trades made while the app was closed: each core sends what the phone has not seen yet
        // as soon as it connects.
        val syncing = cores.filter { it.reportSync != null }
        if (syncing.isNotEmpty()) {
            Text(
                tr("Догружаю сделки с ядер: ") + syncing.joinToString(", ") { c ->
                    val (got, pct) = c.reportSync!!
                    "${c.name} — $got" + (pct?.let { " ($it%)" } ?: "")
                },
                color = Palette.amber,
                fontSize = 11.sp,
                modifier = Modifier.padding(horizontal = 10.dp, vertical = 2.dp),
            )
        }
        totals?.let { TotalsLine(it) }
        error?.let {
            Text(it, color = Palette.terminalRed, fontSize = 12.sp, modifier = Modifier.padding(horizontal = 10.dp, vertical = 4.dp))
        }
        if (!loading && error == null && rows.isEmpty()) {
            Text(
                emptyText(period, emptyHint, byId, custom?.first),
                color = Palette.textDim,
                fontSize = 12.sp,
                modifier = Modifier.padding(10.dp),
            )
        }
        LazyColumn(
            modifier = Modifier.fillMaxSize(),
            contentPadding = PaddingValues(start = 6.dp, end = 6.dp, bottom = 6.dp),
            verticalArrangement = Arrangement.spacedBy(2.dp),
        ) {
            // The key comes with the row (withKeys): a key twice in a lazy list ends the app, and
            // a list of keys apart from the rows can lag behind them.
            items(rows, key = { it.key }) { row ->
                TradeRow(row, byId[row.core], wide) {
                    if (row.market.isNotEmpty()) {
                        onPick(row.core, row.market)
                        onClose?.invoke()
                    }
                }
            }
            if (hasMore) {
                item {
                    TextButton(onClick = { scope.launch { read(nextOffset) } }) {
                        Text(tr("Показать ещё"), color = Palette.accent)
                    }
                }
            }
        }
    }

    if (exporting) {
        ExportDialog(
            period = if (custom == null) period.title else dates(),
            onClose = { exporting = false },
            request = { request(0, 0) },
            onNote = { exportNote = it },
        )
    }
}

/**
 * What an empty period says: that it is empty, since when the period runs, the newest trade the
 * phone holds whatever the period, the last 30 days' count, and the emulator's trades left out.
 */
private fun emptyText(period: ReportPeriod, hint: JSONObject?, byId: Map<Long, Core>, from: Long?): String {
    val now = nowMs()
    val clock = DateFormat("dd.MM HH:mm")
    val h = hint ?: JSONObject()
    fun long(key: String): Long? = if (!h.has(key) || h.isNull(key)) null else h.optLong(key)
    val lines = mutableListOf(tr("За этот период закрытых сделок нет (с {0}).", clock.format(from ?: periodStart(period, now))))
    val newest = long("newest_close_ms")?.takeIf { it > 0 }
    if (newest != null) {
        val coin = if (h.isNull("newest_coin")) null else h.optString("newest_coin").takeIf { it.isNotEmpty() }
        val core = long("newest_core")?.let { byId[it]?.name }
        val about = listOfNotNull(coin, core)
        lines += tr("Последняя сделка на телефоне: {0}", clock.format(newest)) +
            (if (about.isEmpty()) "" else " — " + about.joinToString(" · ")) + "."
    }
    val month = long("month_trades")
    when {
        month != null && month > 0 -> lines += tr("За 30 дней на телефоне сделок: {0} — выберите «7 дней» или «30 дней».", month)
        month == 0L && newest == null -> lines += tr("Сделок с ядер на телефоне пока нет: история приходит в фоне после подключения, строка «Догружаю сделки» показывает ход.")
    }
    val emulated = long("emulator_trades")
    if (emulated != null && emulated > 0) {
        lines += tr("В этом периоде сделок эмулятора: {0} — включите «Эмулятор», чтобы их увидеть.", emulated)
    }
    return lines.joinToString("\n")
}

/** A strategy of the period for the filter: its name, its trades and their profit. */
internal data class StrategyChoice(val name: String, val trades: Long, val profit: Double?, val pf: String, val win: Double?)

/** A strategy the core gave no name: `#id@core`, as the report spells it. */
private val NAMELESS_STRATEGY = Regex("""^#(\d+)@(\d+)$""")

/** One core's funding in the strategy list: `~funding@core` (the bridge's `reports.rs`). */
private val FUNDING_CHOICE = Regex("""^~funding@(\d+)$""")

private fun isFundingChoice(name: String) = FUNDING_CHOICE.matches(name.trim())

/**
 * What a strategy is called on screen. One the core gave no name comes as `#id@core`: `#0@2` is a
 * hand-placed trade of core 2, `#5@2` that core's strategy 5 — «Ручная», «Стратегия 5». With
 * [byId] the core is named after it, for a list that mixes cores ([many]: «Ручные»); a trade's
 * row names its core already.
 */
internal fun strategyTitle(name: String, byId: Map<Long, Core>? = null, many: Boolean = false): String {
    FUNDING_CHOICE.matchEntire(name.trim())?.let { funding ->
        val core = funding.groupValues[1].toLongOrNull()?.let { byId?.get(it) }?.name
        return if (core.isNullOrEmpty()) tr("Фандинг") else tr("Фандинг · {0}", core)
    }
    val match = NAMELESS_STRATEGY.matchEntire(name.trim()) ?: return name
    val sid = match.groupValues[1]
    val base = when {
        sid != "0" -> tr("Стратегия {0}", sid)
        many -> tr("Ручные")
        else -> tr("Ручная")
    }
    val core = match.groupValues[2].toLongOrNull()?.let { byId?.get(it) }?.name
    return if (core.isNullOrEmpty()) base else "$base · $core"
}

private fun parseStrategies(rows: JSONArray): List<StrategyChoice> =
    (0 until rows.length()).mapNotNull { at ->
        val row = rows.optJSONArray(at) ?: return@mapNotNull null
        StrategyChoice(
            name = if (row.isNull(0)) "" else row.optString(0),
            trades = row.optLong(1),
            profit = row.num(2),
            pf = profitFactor(row.num(3), row.num(4)),
            win = row.num(5),
        )
    }

/** The coin search: part of a coin's name, `BTC`, `pepe`. */
@Composable
private fun CoinField(value: String, onChange: (String) -> Unit) {
    val shape = RoundedCornerShape(6.dp)
    BasicTextField(
        value = value,
        onValueChange = { onChange(it.take(20)) },
        singleLine = true,
        textStyle = TextStyle(color = Palette.chartStrong, fontSize = 12.sp, fontFamily = FontFamily.Monospace),
        cursorBrush = SolidColor(Palette.accent),
        modifier = Modifier
            .width(110.dp)
            .height(24.dp)
            .clip(shape)
            .background(Palette.chartButton)
            .border(1.dp, if (value.isNotEmpty()) Palette.accent else Palette.chartEdge, shape),
        decorationBox = { inner ->
            Box(modifier = Modifier.padding(horizontal = 8.dp), contentAlignment = Alignment.CenterStart) {
                if (value.isEmpty()) Text(tr("Монета"), color = Palette.textDim, fontSize = 12.sp)
                inner()
            }
        },
    )
}

@Composable
private fun Chip(text: String, selected: Boolean, onClick: () -> Unit) {
    val shape = RoundedCornerShape(6.dp)
    Box(
        modifier = Modifier
            .height(22.dp)
            .clip(shape)
            .background(if (selected) Palette.accent.copy(alpha = 0.22f) else Palette.chartButton)
            .border(1.dp, if (selected) Palette.accent else Palette.chartEdge, shape)
            .clickable(onClick = onClick)
            .padding(horizontal = 8.dp),
        contentAlignment = Alignment.Center,
    ) {
        Text(text, fontSize = 11.sp, color = if (selected) Palette.accent else Palette.chartLabel, maxLines = 1)
    }
}

/** One figure of the totals: its caption, its value and the value's colour. */
private data class TotalFigure(val title: String, val value: String, val color: androidx.compose.ui.graphics.Color = Palette.chartStrong)

/**
 * The period's totals in an even grid, each figure centered in its cell: as many to a row as fit
 * (at least [FIGURE_CELL] each), the rows as even as they can be. Upright, on a narrow screen,
 * «Плюс / минус» and «Винрейт» stay out; on its side every figure shows.
 */
@Composable
private fun TotalsLine(t: ReportTotals) {
    BoxWithConstraints(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 6.dp, vertical = 4.dp),
    ) {
        val upright = maxWidth < WIDE_TOTALS
        val profit = t.profit
        val figures = buildList {
            add(TotalFigure(tr("Сделок"), t.trades.toString()))
            add(
                TotalFigure(
                    tr("Профит"),
                    profit?.let { dealMoney(it) } ?: "—",
                    when {
                        profit == null -> Palette.chartStrong
                        profit < 0 -> Palette.terminalRed
                        else -> Palette.terminalGreen
                    },
                ),
            )
            if (!upright) {
                add(TotalFigure(tr("Плюс / минус"), "${t.wins} / ${t.losses}"))
                add(TotalFigure("Profit Factor", t.pf))
                if (t.wins > 0) t.grossWin?.let { add(TotalFigure("Ø +", dealMoney(it / t.wins))) }
                if (t.losses > 0) t.grossLoss?.let { add(TotalFigure("Ø −", dealMoney(-kotlin.math.abs(it) / t.losses))) }
                t.winrate?.let { add(TotalFigure(tr("Винрейт"), fmt("%.0f%%", it))) }
            }
            t.pctAvg?.let { add(TotalFigure(tr("Средний"), fmt("%+.2f%%", it))) }
            t.volume?.let { add(TotalFigure(tr("Объём"), "${plainVolume(it)}$")) }
            t.maxWin?.let { add(TotalFigure(tr("Лучшая"), dealMoney(it), Palette.terminalGreen)) }
            t.maxLoss?.let { add(TotalFigure(tr("Худшая"), dealMoney(it), Palette.terminalRed)) }
            if (t.unvalued > 0) add(TotalFigure(tr("Без курса USDT"), t.unvalued.toString(), Palette.amber))
        }
        val fit = (maxWidth / FIGURE_CELL).toInt().coerceAtLeast(1)
        val rows = (figures.size + fit - 1) / fit
        val perRow = ((figures.size + rows - 1) / rows.coerceAtLeast(1)).coerceAtLeast(1)
        Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
            for (line in figures.chunked(perRow)) {
                Row(modifier = Modifier.fillMaxWidth()) {
                    for (figure in line) Figure(figure, Modifier.weight(1f))
                    // A short last row keeps the cells of the rows above.
                    repeat(perRow - line.size) { Spacer(Modifier.weight(1f)) }
                }
            }
        }
    }
}

/** Narrower than this the panel stands upright on a phone: the shorter set of totals. */
private val WIDE_TOTALS = 600.dp

/** The least room a figure of the totals gets. */
private val FIGURE_CELL = 84.dp

private fun plainVolume(value: Double): String = when {
    value >= 1_000_000 -> fmt("%.2fM", value / 1_000_000)
    value >= 1_000 -> fmt("%.1fK", value / 1_000)
    else -> fmt("%.0f", value)
}

@Composable
private fun Figure(figure: TotalFigure, modifier: Modifier = Modifier) {
    Column(modifier = modifier, horizontalAlignment = Alignment.CenterHorizontally) {
        Text(figure.title, fontSize = 10.sp, color = Palette.textDim, maxLines = 1, textAlign = TextAlign.Center)
        Text(
            figure.value,
            fontSize = 13.sp,
            fontWeight = FontWeight.Bold,
            fontFamily = FontFamily.Monospace,
            color = figure.color,
            maxLines = 1,
            textAlign = TextAlign.Center,
        )
    }
}

/** The panel's width from which a trade's row also shows its prices and amounts. */
private val WIDE_ROW_FROM = 560.dp

/** `3 048.39`, `12.5K`, `1.20M`: an amount of the trade's own currency. */
private fun dealAmount(value: Double): String {
    val abs = kotlin.math.abs(value)
    return when {
        abs >= 1_000_000 -> fmt("%.2fM", value / 1_000_000)
        abs >= 100_000 -> fmt("%.1fK", value / 1_000)
        abs >= 1 -> fmt("%.2f", value)
        else -> fmt("%.6f", value)
    }
}

/** A caption over a figure, in the middle of a wide trade row. */
@Composable
private fun RowFigure(title: String, value: String) {
    Column(modifier = Modifier.padding(start = 14.dp), horizontalAlignment = Alignment.End) {
        Text(title, fontSize = 10.sp, color = Palette.textDim, maxLines = 1)
        Text(value, fontSize = 12.sp, fontFamily = FontFamily.Monospace, color = Palette.chartStrong, maxLines = 1)
    }
}

/**
 * One trade. [wide] — the panel lies on its side — adds, between the trade and its result, the
 * entry and exit prices, and what the trade went in with and came out with in its own currency.
 */
@Composable
private fun TradeRow(row: ReportRow, core: Core?, wide: Boolean, onClick: () -> Unit) {
    val money = row.usdt
    val color = when {
        money != null -> if (money < 0) Palette.terminalRed else Palette.terminalGreen
        row.pct != null -> if (row.pct < 0) Palette.terminalRed else Palette.terminalGreen
        else -> Palette.chartLabel
    }
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(6.dp))
            .background(Palette.chartCard)
            .clickable(enabled = row.market.isNotEmpty(), onClick = onClick)
            .padding(horizontal = 8.dp, vertical = 5.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        val logo = core?.let { brandLogo(it.brand) }
        if (logo != null) {
            Image(
                painter = imagePainter(logo),
                contentDescription = null,
                modifier = Modifier
                    .size(14.dp)
                    .clip(RoundedCornerShape(3.dp)),
            )
            Spacer(Modifier.width(6.dp))
        }
        Column(modifier = Modifier.weight(1f)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(
                    bareCoin(row.coin),
                    fontWeight = FontWeight.Bold,
                    fontSize = 13.sp,
                    color = Palette.chartStrong,
                    maxLines = 1,
                )
                Text(
                    if (row.short) "  Short" else "  Long",
                    fontSize = 11.sp,
                    color = if (row.short) Palette.terminalRed else Palette.terminalGreen,
                )
                row.leverage?.takeIf { it > 1.0 }?.let {
                    Text(" ${it.toInt()}x", fontSize = 11.sp, color = Palette.textDim)
                }
                Text(
                    "  " + (row.closeMs?.let { timeFormat.format(it) } ?: ""),
                    fontSize = 11.sp,
                    color = Palette.textDim,
                    maxLines = 1,
                )
            }
            Text(
                if (row.funding) {
                    // «Bin-FUT · AI - 1 · Фандинг»: the position's strategy, not «Ручная».
                    listOfNotNull(
                        core?.name,
                        row.position?.split(", ")?.joinToString(", ") { strategyTitle(it) },
                        tr("Фандинг"),
                    ).joinToString(" · ")
                } else {
                    listOfNotNull(
                        core?.name,
                        row.strategy.ifEmpty { null }?.let { strategyTitle(it) },
                        row.reason.ifEmpty { null },
                    ).joinToString(" · ")
                },
                fontSize = 11.sp,
                color = Palette.textDim,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
        if (wide && !row.funding) {
            val entry = row.buy?.takeIf { it > 0 }
            val exit = row.sell?.takeIf { it > 0 }
            if (entry != null && exit != null) {
                RowFigure(tr("Вход → выход"), formatPrice(entry) + " → " + formatPrice(exit))
            }
            // What came out is what went in plus the result: the report's money is net of fees.
            val spent = row.spent?.takeIf { it > 0 }
            val result = row.native
            if (spent != null && result != null) {
                RowFigure(
                    tr("Вложено → получено") + if (row.currency.isNotEmpty()) ", ${row.currency}" else "",
                    dealAmount(spent) + " → " + dealAmount(spent + result),
                )
            }
            Spacer(Modifier.width(14.dp))
        }
        Column(horizontalAlignment = Alignment.End) {
            Text(
                when {
                    money != null -> dealMoney(money)
                    row.native != null -> fmt("%+.4f %s", row.native, row.currency)
                    else -> "—"
                },
                fontFamily = FontFamily.Monospace,
                fontWeight = FontWeight.Bold,
                fontSize = 13.sp,
                color = color,
                maxLines = 1,
            )
            row.pct?.let {
                Text(
                    fmt("%+.2f%%", it),
                    fontFamily = FontFamily.Monospace,
                    fontSize = 11.sp,
                    color = color,
                    maxLines = 1,
                )
            }
        }
    }
}
