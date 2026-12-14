package app.moonmobile.ui

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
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
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import app.moonmobile.core.Core
import app.moonmobile.core.Session
import app.moonmobile.core.StationWatch
import app.moonmobile.core.WatchedChart
import app.moonmobile.text.fmt
import kotlinx.coroutines.launch

/** With less free memory than this on the station's server the figure is shown as a warning. */
private const val MEMORY_TIGHT_MB = 150L

/**
 * Settings → График → «Монеты станции»: the markets the station streams around the clock so
 * that their charts open on ticks ([StationWatch]) — what the list is for, what it costs in the
 * station server's memory, the server's memory now, and the list itself, each market with what
 * the station holds of it and a ✕ to take it off. A market is added from its chart, by the ☆
 * beside its name.
 */
@Composable
internal fun WatchSection(viaStation: Boolean, cores: List<Core>) {
    val watch by StationWatch.state.collectAsState()
    val scope = rememberCoroutineScope()
    var error by remember { mutableStateOf<String?>(null) }
    LaunchedEffect(viaStation) {
        if (viaStation) {
            val reply = StationWatch.refresh()
            error = if (reply.ok) null else Session.describeError(reply)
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
                "из этого списка она держит поток включённым и хранит последний час тиков, и их график " +
                "сразу открывается тиками. Тики копятся с момента добавления монеты: задним числом их " +
                "взять неоткуда. Чтобы добавить монету, откройте её график и нажмите ☆ рядом с названием. " +
                "До 30 монет.",
            style = small,
            color = Palette.textDim,
        )
        Text(
            "Память. Тики лежат в оперативной памяти сервера станции: тихая монета занимает около 1 МБ, " +
                "очень активная — до 6 МБ, 30 активных — до 180 МБ. На сервере с 1 ГБ начните с 10–15 монет " +
                "и следите за свободной памятью ниже. Когда её остаётся меньше 64 МБ, станция сама " +
                "укорачивает историю тиков, чтобы серверу хватило памяти.",
            style = small,
            color = Palette.accent,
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
        state.memory?.let { memory ->
            Text(
                "Сервер станции: свободно ${memory.freeMb} из ${memory.totalMb} МБ, шлюз занимает ${memory.usedMb} МБ.",
                style = small,
                color = if (memory.freeMb < MEMORY_TIGHT_MB) Palette.terminalRed else Palette.text,
            )
        }
        if (state.low) {
            Text(
                "Серверу не хватало памяти, и станция укоротила историю тиков. Уберите часть монет.",
                style = small,
                color = Palette.terminalRed,
            )
        }
        Text("Выбрано ${state.charts.size} из ${state.most}", style = MaterialTheme.typography.bodyMedium, color = Palette.text)
        if (state.charts.isEmpty()) {
            Text("Пока пусто.", style = small, color = Palette.textDim)
        }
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
        error?.let { Text(it, style = small, color = Palette.terminalRed) }
    }
}

/** What the station holds of a watched market: «тики за 43 мин · 12.4K», or why none. */
private fun held(chart: WatchedChart): String {
    if (!chart.known) return "этого ядра на станции нет — монета не слушается"
    val from = chart.fromMs
    val to = chart.toMs
    if (chart.ticks == 0 || from == null || to == null) return "тиков пока нет"
    val minutes = ((to - from) / 60_000L).coerceAtLeast(0)
    val count = if (chart.ticks >= 1000) fmt("%.1fK", chart.ticks / 1000.0) else chart.ticks.toString()
    return "тики за $minutes мин · $count"
}
