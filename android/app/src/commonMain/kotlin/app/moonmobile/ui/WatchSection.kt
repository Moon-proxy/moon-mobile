package app.moonmobile.ui

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import app.moonmobile.core.Core
import app.moonmobile.core.Session
import app.moonmobile.core.StationWatch
import app.moonmobile.core.WatchState
import app.moonmobile.core.WatchedChart
import app.moonmobile.json.JSONArray
import app.moonmobile.json.JSONObject
import app.moonmobile.text.fmt
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/** How often the section asks the station again while it is on screen: its memory moves. */
private const val REFRESH_MS = 10_000L

/** The station cuts the histories with less free memory than this; the figures warn before it. */
private const val STATION_FLOOR_MB = 64.0

/**
 * Settings → График → «Монеты станции»: the markets the station streams around the clock so
 * that their charts open on ticks ([StationWatch]). What the list is for; what one market costs
 * in the station server's memory, what the chosen ones and all 30 would, and what they take now,
 * beside the server's free memory — all read from the station, every [REFRESH_MS]; a search to
 * add a market; the list, each market with what the station holds of it and a ✕.
 */
@Composable
internal fun WatchSection(viaStation: Boolean, cores: List<Core>) {
    val watch by StationWatch.state.collectAsState()
    val scope = rememberCoroutineScope()
    var error by remember { mutableStateOf<String?>(null) }
    var note by remember { mutableStateOf<String?>(null) }
    LaunchedEffect(viaStation) {
        while (viaStation) {
            val reply = StationWatch.refresh()
            error = if (reply.ok) null else Session.describeError(reply)
            delay(REFRESH_MS)
        }
    }
    val small = MaterialTheme.typography.bodySmall
    Column(
        modifier = Modifier.fillMaxWidth().padding(vertical = 4.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Text(
            "Ядро отдаёт прошлое только свечами: тики есть лишь с момента, когда включён поток сделок, " +
                "поэтому новый график начинается со свечей. Станция работает круглосуточно — по монетам " +
                "из этого списка она держит поток включённым и хранит последний час тиков (не больше " +
                "200 тыс. на монету: у очень активной монеты это может быть меньше часа), и их график " +
                "сразу открывается тиками. Тики копятся с момента добавления монеты. До 30 монет.",
            style = small,
            color = Palette.textDim,
        )
        if (!viaStation) {
            Text(
                "Список работает при подключении через станцию: напрямую телефон слушает рынок, только " +
                    "пока открыт его график.",
                style = small,
                color = Palette.textDim,
            )
            return@Column
        }
        val state = watch
        if (state == null) {
            Text(error ?: "Спрашиваю станцию…", style = small, color = if (error != null) Palette.terminalRed else Palette.textDim)
            return@Column
        }
        MemoryFigures(state)
        Text("Выбрано ${state.charts.size} из ${state.most}", style = MaterialTheme.typography.bodyMedium, color = Palette.text)
        val names = remember(cores) { cores.associate { it.id to it.name } }
        for (chart in state.charts) {
            Row(modifier = Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                Column(modifier = Modifier.weight(1f)) {
                    Text(
                        marketTitle(chart.core, chart.market) + (names[chart.core]?.let { " · $it" } ?: ""),
                        style = MaterialTheme.typography.bodyMedium,
                        color = Palette.text,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    Text(held(chart), style = small, color = Palette.textDim, maxLines = 1)
                }
                Text(
                    "✕",
                    color = Palette.terminalRed,
                    modifier = Modifier
                        .clickable {
                            scope.launch {
                                val rest = state.charts.filter { it !== chart }.map { it.core to it.market }
                                val reply = StationWatch.set(rest)
                                error = if (reply.ok) null else Session.describeError(reply)
                            }
                        }
                        .padding(horizontal = 14.dp, vertical = 8.dp),
                )
            }
        }
        AddMarket(cores = cores.filter { it.active }, state = state) { core, market, title ->
            scope.launch {
                note = StationWatch.toggle(core, market, title)
            }
        }
        note?.let { Text(it, style = small, color = Palette.textDim) }
        error?.let { Text(it, style = small, color = Palette.terminalRed) }
    }
}

/**
 * The station server's memory and what the watched markets cost in it, as the station tells it:
 * one market at most, the chosen ones and all of them at most, what they take now, and what is
 * free. In red when the chosen ones could leave less free than the station keeps.
 */
@Composable
private fun MemoryFigures(state: WatchState) {
    val small = MaterialTheme.typography.bodySmall
    val coin = state.coinMostBytes / MB
    val chosen = state.charts.size * coin
    Text(
        "Память сервера станции. Одна монета — до ${mb(coin)} МБ, выбранные ${state.charts.size} — до " +
            "${mb(chosen)} МБ, все ${state.most} — до ${mb(state.most * coin)} МБ. Сейчас монеты занимают " +
            "${mb(state.bytes / MB)} МБ.",
        style = small,
        color = Palette.accent,
    )
    val memory = state.memory ?: return
    // What the chosen ones may still grow by, against what the server has to spare.
    val more = (chosen - state.bytes / MB).coerceAtLeast(0.0)
    val tight = memory.freeMb - more < STATION_FLOOR_MB
    Text(
        "Свободно на сервере: ${memory.freeMb} из ${memory.totalMb} МБ (шлюз занимает ${memory.usedMb} МБ)." +
            if (tight) {
                " Выбранным монетам может не хватить: когда свободной памяти остаётся меньше " +
                    "${STATION_FLOOR_MB.toInt()} МБ, станция укорачивает историю тиков."
            } else {
                ""
            },
        style = small,
        color = if (tight) Palette.terminalRed else Palette.text,
    )
    if (state.low) {
        Text(
            "Серверу не хватало памяти, и станция укоротила историю тиков. Уберите часть монет.",
            style = small,
            color = Palette.terminalRed,
        )
    }
}

/** A market found by the search: its core, its name as the core gives it, and its title. */
private data class Found(val core: Long, val market: String)

/**
 * «Добавить монету»: a search over the active cores' markets, each found market with a ☆ to put
 * it on the station's list (★ when it is on, a tap takes it off).
 */
@Composable
private fun AddMarket(cores: List<Core>, state: WatchState, onToggle: (Long, String, String) -> Unit) {
    var query by remember { mutableStateOf("") }
    var found by remember { mutableStateOf<List<Found>>(emptyList()) }
    var searching by remember { mutableStateOf(false) }
    val ids = remember(cores) { cores.map { it.id } }
    LaunchedEffect(query, ids) {
        if (query.isBlank()) {
            found = emptyList()
            return@LaunchedEffect
        }
        // One search per pause in the typing, not one per letter.
        delay(300L)
        searching = true
        val list = JSONArray().also { array -> ids.forEach { array.put(it) } }
        val reply = Session.call(
            JSONObject().put("op", "search").put("cores", list).put("query", query.trim()).put("limit", 20),
        )
        searching = false
        val rows = if (reply.ok) reply.json.optJSONArray("rows") else null
        found = (0 until (rows?.length() ?: 0)).mapNotNull { at ->
            val row = rows?.optJSONObject(at) ?: return@mapNotNull null
            val core = row.optLong("core")
            val market = row.optString("market")
            // A market the core names by an index comes with its readable name.
            MarketTitles.learn(core, market, if (row.isNull("title")) null else row.optString("title"))
            Found(core, market)
        }
    }
    OutlinedTextField(
        value = query,
        onValueChange = { query = it },
        singleLine = true,
        label = { Text("Добавить монету: BTC, ETHUSDT…") },
        keyboardOptions = KeyboardOptions(capitalization = KeyboardCapitalization.Characters, imeAction = ImeAction.Search),
        modifier = Modifier.fillMaxWidth(),
    )
    if (searching && found.isEmpty()) {
        Text("Ищу…", style = MaterialTheme.typography.bodySmall, color = Palette.textDim)
    } else if (query.isNotBlank() && found.isEmpty()) {
        Text("Не найдено", style = MaterialTheme.typography.bodySmall, color = Palette.textDim)
    }
    val names = remember(cores) { cores.associate { it.id to it.name } }
    for (row in found) {
        val title = marketTitle(row.core, row.market)
        val on = state.has(row.core, row.market)
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .clickable { onToggle(row.core, row.market, title) }
                .padding(vertical = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                title + (names[row.core]?.let { " · $it" } ?: ""),
                style = MaterialTheme.typography.bodyMedium,
                color = Palette.text,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
            Text(
                if (on) "★" else "☆",
                color = if (on) Palette.accent else Palette.textDim,
                modifier = Modifier.padding(horizontal = 14.dp),
            )
        }
    }
}

/** Bytes in a megabyte, as the figures count them. */
private const val MB = 1_048_576.0

/** «5.1», «152»: megabytes, a decimal under ten. */
private fun mb(value: Double): String = if (value < 10) fmt("%.1f", value) else fmt("%.0f", value)

/** What the station holds of a watched market: «тики за 43 мин · 12.4K · 0.3 МБ», or why none. */
private fun held(chart: WatchedChart): String {
    if (!chart.known) return "этого ядра на станции нет — монета не слушается"
    val from = chart.fromMs
    val to = chart.toMs
    if (chart.ticks == 0 || from == null || to == null) return "тиков пока нет"
    val minutes = ((to - from) / 60_000L).coerceAtLeast(0)
    val count = if (chart.ticks >= 1000) fmt("%.1fK", chart.ticks / 1000.0) else chart.ticks.toString()
    return "тики за $minutes мин · $count · ${mb(chart.bytes / MB)} МБ"
}
