package app.moonmobile.text

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import app.moonmobile.core.AppPrefs
import app.moonmobile.core.Native
import app.moonmobile.json.JSONObject
import app.moonmobile.platform.Platform
import app.moonmobile.platform.PlatformContext
import app.moonmobile.ui.readAssetText
import kotlin.concurrent.Volatile

/**
 * The app's languages.
 *
 * Every text is written in Russian in the code and shown through [tr]; the other languages are
 * tables bundled with the app, one file each (lang_en.tsv …): a line is the Russian text, a tab,
 * and its translation, with `\n`, `\t` and `\\` standing for a line break, a tab and a backslash.
 * A text with values in it has them as {0}, {1}… on both sides, in whatever order the language
 * puts them. The bridge reads the same files for what it draws itself (the chart's captions).
 *
 * Texts the bridge makes — errors, notices, the station's steps — come Russian too, perhaps from a
 * station other phones share: [trIn] finds them in the same tables, those with values by their
 * pattern.
 *
 * The language is the phone's, among these four, else English; Settings can choose another. A
 * screen that shows a text through [tr] read the language with it, so it is redrawn when the
 * language changes; nothing has to start again.
 */
object I18n {
    /** The languages by code, each by its own name, in the order Settings lists them. */
    val languages = listOf("ru" to "Русский", "en" to "English", "es" to "Español", "uk" to "Українська")

    /** The language the screens speak. Read in a composable, the screen follows a change. */
    var lang by mutableStateOf("ru")
        private set

    @Volatile
    private var tables: Tables = Tables.NONE

    @Volatile
    private var started = false

    /** Read the chosen language and its table. Again later, it does nothing. */
    fun start(context: PlatformContext) {
        if (started) return
        started = true
        use(context, chosen(context))
    }

    /** What Settings shows as chosen: a code, or "" for the phone's language. */
    fun choice(context: PlatformContext): String = AppPrefs.text(context, PREF, "")

    /** Choose a language ("" follows the phone) and speak it from now on. */
    fun choose(context: PlatformContext, code: String) {
        AppPrefs.setText(context, PREF, code)
        use(context, chosen(context))
    }

    /** The language the phone itself is set to, as the app would speak it. */
    fun phoneLanguage(): String = fromSystem(Platform.systemLanguage())

    private fun chosen(context: PlatformContext): String =
        choice(context).takeIf { code -> languages.any { it.first == code } } ?: phoneLanguage()

    /**
     * The app's language for a phone set to `code` (ISO 639: "uk", "es-MX"…). A phone in a
     * language the app does not speak gets English, but one in a language of the former USSR,
     * where Russian is widely read, gets Russian.
     */
    fun fromSystem(code: String): String =
        when (code.lowercase().substringBefore('-').substringBefore('_')) {
            "ru", "be", "kk", "ky", "tg" -> "ru"
            "uk" -> "uk"
            "es" -> "es"
            else -> "en"
        }

    private fun use(context: PlatformContext, code: String) {
        // A table that will not read leaves the texts Russian rather than the app closed.
        tables = if (code == "ru") Tables.NONE else Tables.of(runCatching { readAssetText(context, "lang_$code.tsv") }.getOrDefault(""))
        lang = code
        // The bridge draws the chart's captions in it.
        runCatching { Native.call(JSONObject().put("op", "lang").put("lang", code).toString()) }
    }

    /** The changelog in the app's language: its own file where there is one, else the Russian. */
    fun changelogName(context: PlatformContext): String {
        if (lang == "ru") return "changelog.txt"
        val own = "changelog_$lang.txt"
        val there = runCatching { readAssetText(context, own).isNotBlank() }.getOrDefault(false)
        return if (there) own else "changelog.txt"
    }

    fun tr(text: String, args: Array<out Any?>): String {
        // Read in a composable, the language ties it to the screen: a change redraws the text.
        if (lang == "ru" && args.isEmpty()) return text
        val found = tables.exact[text] ?: text
        return if (args.isEmpty()) found else fill(found, args.map { it.toString() })
    }

    fun trIn(text: String): String {
        val now = tables
        if (now === Tables.NONE || text.isEmpty()) return text
        return now.translate(text)
    }

    private const val PREF = "lang"
}

/** [text] — Russian, with values as {0}, {1}… — in the app's language, with [args] in their places. */
fun tr(text: String, vararg args: Any?): String = I18n.tr(text, args)

/** A Russian text the bridge or a station made, in the app's language where the tables know it. */
fun trIn(text: String): String = I18n.trIn(text)

/** [template] with each {n} replaced by [values] n; a {n} with no value stays. */
internal fun fill(template: String, values: List<String>): String {
    val out = StringBuilder(template.length + 16)
    var at = 0
    while (at < template.length) {
        val open = template.indexOf('{', at)
        if (open < 0) break
        val close = template.indexOf('}', open + 1)
        val index = if (close > open) template.substring(open + 1, close).toIntOrNull() else null
        out.append(template, at, open)
        if (index != null && index in values.indices) {
            out.append(values[index])
            at = close + 1
        } else {
            out.append('{')
            at = open + 1
        }
    }
    out.append(template, at, template.length)
    return out.toString()
}

/** One language's table: the texts by their Russian, and those with values as patterns. */
private class Tables(val exact: Map<String, String>, val patterns: List<Pair<Pattern, String>>) {
    fun translate(text: String): String {
        exact[text]?.let { return it }
        for ((pattern, value) in patterns) {
            val values = pattern.matches(text) ?: continue
            return fill(value, values.map { exact[it] ?: it })
        }
        if ('\n' in text) return text.split('\n').joinToString("\n") { translate(it) }
        return text
    }

    companion object {
        val NONE = Tables(emptyMap(), emptyList())

        fun of(file: String): Tables {
            val exact = HashMap<String, String>()
            for (line in file.lineSequence()) {
                if (line.isBlank() || line.startsWith("#")) continue
                val tab = line.indexOf('\t')
                if (tab <= 0) continue
                val value = unescape(line.substring(tab + 1))
                if (value.isNotEmpty()) exact[unescape(line.substring(0, tab))] = value
            }
            val patterns = exact.entries.filter { '{' in it.key }.mapNotNull { (key, value) ->
                Pattern.of(key)?.let { it to value }
            }
                // The one that says most first: "{0} МБ" would take any text that ends so.
                .sortedByDescending { it.first.said }
            return Tables(exact, patterns)
        }

        private fun unescape(text: String): String {
            if ('\\' !in text) return text
            val out = StringBuilder(text.length)
            var at = 0
            while (at < text.length) {
                val c = text[at]
                if (c == '\\' && at + 1 < text.length) {
                    when (val next = text[at + 1]) {
                        'n' -> out.append('\n')
                        't' -> out.append('\t')
                        else -> out.append(next)
                    }
                    at += 2
                } else {
                    out.append(c)
                    at++
                }
            }
            return out.toString()
        }
    }
}

/** A text with values: the literal pieces between its {n}, and the order the values come in. */
private class Pattern(private val pieces: List<String>, private val slots: List<Int>) {
    /** How much of a text the pattern fixes: the length of its literal pieces. */
    val said: Int = pieces.sumOf { it.length }

    /** The values of [text] by their index when it reads as this pattern; null when it does not. */
    fun matches(text: String): List<String>? {
        val first = pieces.first()
        val last = pieces.last()
        if (!text.startsWith(first) || text.length < first.length + last.length) return null
        var rest = text.substring(first.length)
        val found = ArrayList<String>(slots.size)
        for (at in 1 until pieces.size) {
            val piece = pieces[at]
            val end = if (at == pieces.size - 1) {
                if (!rest.endsWith(piece)) return null
                rest.length - piece.length
            } else {
                rest.indexOf(piece).takeIf { it >= 0 } ?: return null
            }
            found.add(rest.substring(0, end))
            rest = rest.substring(end + piece.length)
        }
        val values = MutableList(slots.max() + 1) { "" }
        slots.forEachIndexed { at, slot -> values[slot] = found[at] }
        return values
    }

    companion object {
        /** Null for a text whose values stand side by side: nothing would tell them apart. */
        fun of(key: String): Pattern? {
            val pieces = mutableListOf(StringBuilder())
            val slots = mutableListOf<Int>()
            var at = 0
            while (at < key.length) {
                val open = key.indexOf('{', at)
                if (open < 0) break
                val close = key.indexOf('}', open + 1)
                val index = if (close > open) key.substring(open + 1, close).toIntOrNull() else null
                if (index == null) {
                    pieces.last().append(key, at, open + 1)
                    at = open + 1
                    continue
                }
                pieces.last().append(key, at, open)
                slots.add(index)
                pieces.add(StringBuilder())
                at = close + 1
            }
            pieces.last().append(key, at, key.length)
            if (slots.isEmpty()) return null
            val texts = pieces.map { it.toString() }
            if (texts.subList(1, texts.size - 1).any { it.isEmpty() }) return null
            return Pattern(texts, slots)
        }
    }
}
