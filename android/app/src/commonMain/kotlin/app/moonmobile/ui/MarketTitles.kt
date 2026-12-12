package app.moonmobile.ui

import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.mutableStateMapOf
import app.moonmobile.core.Session
import app.moonmobile.json.JSONArray
import app.moonmobile.json.JSONObject
import kotlinx.coroutines.delay

/**
 * Readable names for the markets a core names by an index: Hyperliquid spot's `@156` is
 * `USOL/USDC`, as the bridge reads it from the core's catalog. Every other market shows as it is.
 *
 * Learned from the search and the ranking, whose rows carry the name, and asked for on its own
 * by [marketTitle] for an index shown anywhere else. Kept for the app's run.
 */
internal object MarketTitles {
    private val known = mutableStateMapOf<String, String>()
    // Asked once per run; an answer without a name (the catalog not in yet) lets it be asked again.
    private val asked = HashSet<String>()

    private fun key(core: Long, market: String) = "$core:$market"

    /** Whether the market is an index with nothing of the coin in it. */
    fun indexed(market: String): Boolean = market.substringAfterLast(':').startsWith("@")

    /** The market's readable name, or the market itself. Read in a composable, it updates once learned. */
    fun of(core: Long, market: String): String = known[key(core, market)] ?: market

    fun learn(core: Long, market: String, title: String?) {
        if (!title.isNullOrBlank()) known[key(core, market)] = title
    }

    /** Asks the bridge for an index's name, once. */
    suspend fun fetch(core: Long, market: String) {
        val key = key(core, market)
        if (key in known || !asked.add(key)) return
        val reply = Session.call(
            JSONObject()
                .put("op", "market_titles")
                .put("items", JSONArray().put(JSONObject().put("core", core).put("market", market))),
        )
        val titles = reply.json.optJSONObject("titles")
        val title = if (reply.ok && titles != null && !titles.isNull(key)) titles.optString(key) else null
        if (title.isNullOrBlank()) asked.remove(key) else known[key] = title
    }
}

/**
 * What to show for a market: [MarketTitles.of], asking the bridge for an index it does not know yet.
 *
 * Asked again while the index stays on screen without a name: a core that has just connected
 * names its orders before its catalog is in, and one asking would leave the index standing.
 */
@Composable
internal fun marketTitle(core: Long, market: String): String {
    val title = MarketTitles.of(core, market)
    if (title == market && MarketTitles.indexed(market)) {
        LaunchedEffect(core, market) {
            var wait = TITLE_ASK_AGAIN_MS
            while (MarketTitles.of(core, market) == market) {
                MarketTitles.fetch(core, market)
                delay(wait)
                wait = (wait * 2).coerceAtMost(TITLE_ASK_AGAIN_MOST_MS)
            }
        }
    }
    return title
}

// How soon an index without a name is asked about again, and the longest it waits between askings.
private const val TITLE_ASK_AGAIN_MS = 5_000L
private const val TITLE_ASK_AGAIN_MOST_MS = 60_000L
