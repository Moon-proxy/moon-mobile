package app.moonmobile.ui

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import app.moonmobile.core.Session
import app.moonmobile.core.Telemetry
import app.moonmobile.json.JSONObject
import app.moonmobile.text.fmt
import app.moonmobile.text.nowMs
import app.moonmobile.text.tr
import kotlinx.coroutines.delay

@Composable
internal fun DiagnosticsDialog(close: () -> Unit) {
    val context = platformContext()
    val state by Session.state.collectAsState()
    val mem by Telemetry.memory.collectAsState()
    var sample by remember { mutableStateOf(Telemetry.monitor.value) }
    var now by remember { mutableLongStateOf(nowMs()) }
    var accounts by remember { mutableStateOf<Accounts?>(null) }
    var error by remember { mutableStateOf("") }
    LaunchedEffect(Unit) {
        while (true) {
            sample = Telemetry.monitor.value
            now = nowMs()
            delay(1000)
        }
    }
    LaunchedEffect(state.viaStation, state.phase) {
        while (true) {
            val reply = Session.call(JSONObject().put("op", "accounts").put("refresh", false))
            accounts = if (reply.ok) parseAccounts(reply.json) else null
            error = reply.code
            delay(5000)
        }
    }
    fun money(n: Double?) = when {
        state.balanceHidden -> "•••"
        n == null -> "—"
        else -> fmt("%.2f", n)
    }
    val s = sample
    AlertDialog(
        onDismissRequest = close,
        title = { Text(tr("Диагностика")) },
        confirmButton = { TextButton(onClick = close) { Text("OK") } },
        text = {
            LazyColumn(Modifier.fillMaxWidth().heightIn(max = 510.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                item {
                    Text("MoonMobile " + Session.appVersion(context) + " · MT 0.75.1")
                    Text(if (state.viaStation) "Station · v16 · " + Telemetry.gateway.value else if (state.demo) "Demo" else "Direct")
                    Text(state.link ?: state.phase.name, color = if (s.offline) Palette.terminalRed else Palette.accent)
                    Text("Δt ${(now - s.start)/1000}s · RAM ${mem ?: "—"} MB")
                    Text("Snapshot · ${s.elapsed} ms · " + if (s.last > 0) "${now - s.last} ms ago" else "—")
                    Text(tr("Ошибки / восстановления") + " · ${s.errors} / ${s.recovered}")
                    if (s.frameAt > 0) {
                        Text("Chart · ${if (now-s.frameAt < 2000) s.fps else 0} FPS · ${s.frameMs} ms")
                        Text("Ticks ${s.ticks} · Candles ${s.candles}")
                    }
                }
                state.snapshot?.cores?.forEach { core ->
                    item {
                        val h = core.health
                        Text("#${core.id} ${core.name} · ${core.status}", style = MaterialTheme.typography.titleSmall)
                        Text("Ping ${h.pingMs ?: "—"} ms · API ${h.exchangeMs ?: "—"} ms")
                        Text("CPU ${h.cpuPct ?: "—"}% · RAM ${h.memMb ?: "—"} MB")
                        h.apiQuota?.let { Text("API quota · $it") }
                    }
                }
                item {
                    Text(tr("Расчёт баланса"), style = MaterialTheme.typography.titleMedium)
                    Text("USDT · " + money(accounts?.total))
                    if (error.isNotEmpty()) Text(error, color = Palette.terminalRed)
                }
                accounts?.accounts?.forEach { a ->
                    item {
                        Text("${a.exchange} #${a.number} · ${money(a.total)}", style = MaterialTheme.typography.titleSmall)
                        for (w in a.wallets) {
                            Text(listOfNotNull(w.kind, w.book, w.currency, w.state).joinToString(" · "))
                            Text(w.cores.joinToString() + "  " + money(w.figure) + " → " + money(w.total))
                            w.decisions.forEach { Text(it, color = Palette.accent) }
                            for (asset in w.assets) {
                                val age = asset.priceAtMs?.let { " · cache ${(now-it)/1000}s" }.orEmpty()
                                Text("${asset.coin} · ${money(asset.value)}$age")
                            }
                            if (w.smallCount > 0) Text("+ ${w.smallCount} · ${money(w.smallUsdt)}")
                        }
                        if (a.linked.isNotEmpty()) Text("Linked · " + a.linked.joinToString())
                    }
                }
                accounts?.excluded?.forEach { name -> item { Text("Excluded · $name") } }
                item {
                    Text(tr("История команд"), style = MaterialTheme.typography.titleMedium)
                    Text(tr("ACK означает ответ моста. Исполнение на бирже проверяйте по ордерам."))
                    if (s.commands.isEmpty()) Text("—")
                }
                s.commands.forEach { line -> item { Text(line, style = MaterialTheme.typography.bodySmall) } }
            }
        },
    )
}
