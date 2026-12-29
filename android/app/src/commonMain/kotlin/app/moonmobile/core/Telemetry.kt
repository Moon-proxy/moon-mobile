package app.moonmobile.core

import app.moonmobile.json.JSONObject
import app.moonmobile.text.nowMs
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update

internal data class Monitor(
    val start: Long = 0, val last: Long = 0, val elapsed: Long = 0,
    val errors: Int = 0, val offline: Boolean = false, val recovered: Int = 0,
    val frameAt: Long = 0, val frameMs: Long = 0, val ticks: Int = 0, val candles: Int = 0,
    val bucket: Long = 0, val frames: Int = 0, val fps: Int = 0,
    val commands: List<String> = emptyList(),
)

/** Session-only measurements. Never retain request bodies, addresses, order IDs or raw replies. */
internal object Telemetry {
    val gateway = MutableStateFlow("")
    val memory = MutableStateFlow<Int?>(null)
    val monitor = MutableStateFlow(Monitor())
    fun opened() { monitor.value = Monitor(start = nowMs()) }
    fun poll(start: Long, ok: Boolean) {
        if (!ok) return failed()
        val now = nowMs()
        monitor.update { it.copy(last = now, elapsed = (now - start).coerceAtLeast(0),
            offline = false, recovered = it.recovered + if (it.offline) 1 else 0) }
    }
    fun failed() = monitor.update { it.copy(offline = true, errors = it.errors + 1) }
    fun frame(start: Long, json: JSONObject) {
        val now = nowMs()
        monitor.update {
            val gap = now - it.bucket
            val reset = gap >= 1000 || gap < 0
            it.copy(frameAt = now, frameMs = (now - start).coerceAtLeast(0),
                ticks = json.optInt("ticks"), candles = json.optInt("candles"),
                bucket = if (reset) now else it.bucket, frames = if (reset) 1 else it.frames + 1,
                fps = if (reset) (it.frames * 1000L / gap.coerceAtLeast(1)).toInt() else it.fps)
        }
    }
    private val tracked = setOf("cancel_order", "move_line", "order_panic", "take_to", "split_order",
        "join_sells", "set_core_active", "cancel_market_buys", "place_order", "new_order", "set_leverage", "panic_market", "set_control", "run")
    fun command(start: Long, req: JSONObject, reply: Reply) {
        val op = req.optString("op")
        if (op !in tracked) return
        val status = if (reply.ok) "ACK" else reply.code.take(32).ifEmpty { "?" }
        monitor.update {
            if (start < it.start) it else it.copy(commands = (listOf(
                "+${(start-it.start)/1000}s · #${req.optLong("core")} $op · $status · ${nowMs()-start} ms"
            ) + it.commands).take(40))
        }
    }
}
