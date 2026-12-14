package app.moonmobile.core

import app.moonmobile.json.JSONArray
import app.moonmobile.json.JSONObject
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import app.moonmobile.text.tr

/** One market the station keeps trades of, and what it holds of it now. */
data class WatchedChart(
    val core: Long,
    val market: String,
    /** False for a core the station no longer has: listed, not streamed. */
    val known: Boolean,
    val ticks: Int,
    /** The oldest and the newest trade held; null with none yet. */
    val fromMs: Long?,
    val toMs: Long?,
    /** The station server's memory its trades take now. */
    val bytes: Long = 0,
)

/** The station server's memory, in megabytes: the gateway's share, what is free, the whole. */
data class WatchMemory(val usedMb: Long, val freeMb: Long, val totalMb: Long)

/** The station's watched markets as it last told them. */
data class WatchState(
    val charts: List<WatchedChart>,
    /** The most markets the station watches. */
    val most: Int,
    /** How far back it holds a watched market's trades. */
    val backMs: Long,
    /** Null where the station cannot tell (not Linux). */
    val memory: WatchMemory?,
    /** Memory ran low a short while ago and the station cut the histories. */
    val low: Boolean,
    /** What the watched markets' trades take on the station's server now. */
    val bytes: Long = 0,
    /** The most one watched market takes there. */
    val coinMostBytes: Long = 0,
) {
    fun has(core: Long, market: String): Boolean = charts.any { it.core == core && it.market == market }
}

/**
 * The markets the station streams around the clock so that their charts open on ticks: the list
 * is the station's, kept there, and this is the app's copy of it — read when a screen that shows
 * it opens, and replaced by every answer to a change.
 *
 * A core hands out the past as candles alone; ticks are had only while a market's trades are
 * streamed. The station runs day and night, so a market it watches has its last hour of ticks
 * ready whenever its chart is opened. Only through the station: a phone connected straight to
 * the cores streams nothing while the app is closed.
 */
object StationWatch {
    private val flow = MutableStateFlow<WatchState?>(null)

    /** Null until the station has answered once in this connection. */
    val state: StateFlow<WatchState?> = flow

    /** Ask the station for the list. */
    suspend fun refresh(): Reply = took(Session.call(JSONObject().put("op", "watch")))

    /** Replace the list on the station. */
    suspend fun set(charts: List<Pair<Long, String>>): Reply {
        val list = JSONArray()
        for ((core, market) in charts) list.put(JSONObject().put("core", core).put("market", market))
        return took(Session.call(JSONObject().put("op", "watch_set").put("charts", list)))
    }

    /**
     * Put the market on the list, or take it off when it is there.
     *
     * @return What to tell the user: what the station now does, or why it did not.
     */
    suspend fun toggle(core: Long, market: String, title: String): String {
        val known = flow.value ?: refresh().let { reply ->
            flow.value ?: return Session.describeError(reply)
        }
        val listed = known.charts.map { it.core to it.market }
        if (known.has(core, market)) {
            val reply = set(listed - (core to market))
            return if (reply.ok) tr("{0} убрана из монет станции", title) else Session.describeError(reply)
        }
        if (listed.size >= known.most) {
            return tr("У станции уже {0} монет из {1}. Уберите лишнюю: Настройки → График → Монеты станции.", known.most, known.most)
        }
        val reply = set(listed + (core to market))
        return if (reply.ok) {
            tr("Станция копит тики по {0}: через час график будет открываться с часом тиков", title)
        } else {
            Session.describeError(reply)
        }
    }

    /** The connection changed: the list is another station's, or nobody's. */
    fun forget() {
        flow.value = null
    }

    private fun took(reply: Reply): Reply {
        if (reply.ok) flow.value = parse(reply.json)
        return reply
    }

    private fun parse(json: JSONObject): WatchState {
        val rows = json.optJSONArray("charts")
        val charts = (0 until (rows?.length() ?: 0)).mapNotNull { at ->
            val row = rows?.optJSONObject(at) ?: return@mapNotNull null
            WatchedChart(
                core = row.optLong("core"),
                market = row.optString("market"),
                known = row.optBoolean("known", true),
                ticks = row.optInt("ticks"),
                fromMs = if (row.isNull("from_ms")) null else row.optLong("from_ms"),
                toMs = if (row.isNull("to_ms")) null else row.optLong("to_ms"),
                bytes = row.optLong("bytes"),
            )
        }
        val memory = json.optJSONObject("memory")?.let {
            WatchMemory(usedMb = it.optLong("used_mb"), freeMb = it.optLong("free_mb"), totalMb = it.optLong("total_mb"))
        }
        return WatchState(
            charts = charts,
            most = json.optInt("most", 30),
            backMs = json.optLong("back_ms", 3_600_000L),
            memory = memory,
            low = json.optBoolean("low", false),
            bytes = json.optLong("bytes"),
            coinMostBytes = json.optLong("coin_most_bytes"),
        )
    }
}
