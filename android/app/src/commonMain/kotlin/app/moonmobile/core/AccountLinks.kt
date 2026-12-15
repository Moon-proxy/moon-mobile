package app.moonmobile.core

import app.moonmobile.json.JSONObject
import app.moonmobile.platform.PlatformContext

/**
 * The exchange accounts the user tied cores of unknown account to: core name → the account's key.
 *
 * A core that did not state its account number (a Binance core whose handshake carried no uid)
 * shows in the balances window as an account of its own, «аккаунт не определён», and its money is
 * counted again when it is in fact a wallet of an account listed above. Tied, its wallet joins
 * that account and is counted once (`accounts::set_links` in the bridge).
 *
 * Kept on the phone by core name, so a tie made through the station holds on a direct connection
 * too; sent to the bridge at each connection and on each change. Renaming the core undoes it.
 */
object AccountLinks {
    private const val PREF = "account_links"

    /** Every tie, core name → account key. */
    fun all(context: PlatformContext): Map<String, String> {
        val text = AppPrefs.text(context, PREF, "")
        if (text.isBlank()) return emptyMap()
        return runCatching {
            val json = JSONObject(text)
            json.keys().asSequence().associateWith { json.optString(it) }.filterValues { it.isNotBlank() }
        }.getOrDefault(emptyMap())
    }

    /** Tie core [core] to the account [key], or untie it with `null`; the bridge learns at once. */
    fun set(context: PlatformContext, core: String, key: String?) {
        val links = all(context).toMutableMap()
        if (key == null) links.remove(core) else links[core] = key
        save(context, links)
    }

    /** Untie every core tied to the account [key]. */
    fun untieAll(context: PlatformContext, key: String) {
        save(context, all(context).filterValues { it != key })
    }

    private fun save(context: PlatformContext, links: Map<String, String>) {
        AppPrefs.setText(context, PREF, JSONObject(links).toString())
        Session.send(request(context))
    }

    /** The call that hands the ties to the bridge (and, through a station, to its gateway). */
    fun request(context: PlatformContext): JSONObject =
        JSONObject().put("op", "account_links").put("links", JSONObject(all(context)))
}
