package app.moonmobile.core

import app.moonmobile.platform.PlatformContext as Context
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import app.moonmobile.platform.prefsOf
import kotlin.concurrent.Volatile
import kotlin.math.roundToLong
import app.moonmobile.text.tr

/**
 * What the chart screen remembers across launches: the six order sizes and the six take-profit
 * percentages of its top bar with the chosen one of each, the price scale and the time window.
 */
data class ChartSettings(
    /** Order sizes in USD, as the terminal's F1–F6 presets are. */
    val sizes: List<Double>,
    val sizeSel: Int,
    /** Take-profit distances from the entry price, in percent. */
    val takes: List<Double>,
    val takeSel: Int,
    /** Visible price range as a percentage of the price; 0 fits it to what is on screen. */
    val scalePct: Double,
    val spanMs: Long,
    /** Work the chart with a crosshair moved like a touchpad instead of the bare touch screen. */
    val cursorMode: Boolean,
    /** On a spot market one tap on the book places the order; otherwise a double tap does. */
    val spotSingleTap: Boolean,
    /** Put a stop loss [stopPct] from the entry on each order placed from the chart. */
    val stopOn: Boolean,
    val stopPct: Double,
)

/** What the chart draws besides prices and trades (Settings → График). */
data class ChartLayers(
    /** The futures mark price line, orange, as Moonbot draws it. */
    val markLine: Boolean = true,
    /** The market's liquidations as small dots. */
    val liquidations: Boolean = true,
    /** Detect cards with only their first two lines: the coin, the move, the kind, the core. */
    val compactDetects: Boolean = false,
    /**
     * When the chart's session result (`Сес:` beside the funding) starts over: [SESSION_DAY] at
     * the widget's day end, [SESSION_MONTH] on the first of the month at that time, or
     * [SESSION_NEVER].
     */
    val session: String = SESSION_DAY,
    /** Join and Split on the chart: a held take's sells into one, or in two. */
    val joinSplit: Boolean = true,
    /**
     * The grid stays put on the screen, the prices and times at its lines changing as the chart
     * moves; off, its lines lie on round prices and times and move with the chart.
     */
    val gridStatic: Boolean = false,
    /** How bright the grid is: [GRID_LEVELS], 0 the dimmest. */
    val gridLevel: Int = 1,
    /**
     * The chart's background while the app is dark and while it is light: [BACKGROUND_THEME] or
     * one of the greys. Two choices, so the chart changes with the theme and each keeps its own.
     */
    val backgroundDark: String = BACKGROUND_THEME,
    val backgroundLight: String = BACKGROUND_THEME,
    /**
     * Two working areas on a tablet held upright: the chart above, and below it a second chart
     * or the app's other sections. Not a layer of the picture, but kept with them: it is set in
     * the same place.
     */
    val twoAreas: Boolean = false,
) {
    /** The chart's background on the light or the dark theme. */
    fun background(light: Boolean): String = if (light) backgroundLight else backgroundDark

    /** Whether that background is a pale one: what lies over the picture is coloured by it. */
    fun paleBackground(light: Boolean): Boolean = when (background(light)) {
        BACKGROUND_DARK_GRAY -> false
        BACKGROUND_LIGHT_GRAY -> true
        else -> light
    }
}

/** The grid's brightness steps, dimmest first. */
val GRID_LEVELS get() = listOf(tr("Тусклая"), tr("Обычная"), tr("Яркая"), tr("Контрастная"))

const val BACKGROUND_THEME = "theme"
const val BACKGROUND_DARK_GRAY = "dark_gray"
const val BACKGROUND_LIGHT_GRAY = "light_gray"
private val BACKGROUNDS = listOf(BACKGROUND_THEME, BACKGROUND_DARK_GRAY, BACKGROUND_LIGHT_GRAY)

const val SESSION_DAY = "day"
const val SESSION_MONTH = "month"
const val SESSION_NEVER = "never"

object ChartPrefs {
    private const val FILE = "moonmobile_chart"

    private val layersFlow = MutableStateFlow(ChartLayers())

    @Volatile
    private var layersRead = false

    /** The chart's layers, read from the preferences the first time. */
    fun layers(context: Context): StateFlow<ChartLayers> {
        if (!layersRead) {
            val prefs = prefsOf(context, FILE)
            // One grey used to stand for both themes: it becomes each theme's own shade of grey.
            val grey = prefs.getString("background", null) in listOf(BACKGROUND_DARK_GRAY, BACKGROUND_LIGHT_GRAY)
            fun background(key: String, ownGrey: String): String =
                prefs.getString(key, null)?.takeIf { it in BACKGROUNDS } ?: if (grey) ownGrey else BACKGROUND_THEME
            layersFlow.value = ChartLayers(
                markLine = prefs.getBoolean("mark_line", true),
                liquidations = prefs.getBoolean("liquidations", true),
                compactDetects = prefs.getBoolean("compact_detects", false),
                session = prefs.getString("session", SESSION_DAY)
                    ?.takeIf { it in listOf(SESSION_DAY, SESSION_MONTH, SESSION_NEVER) } ?: SESSION_DAY,
                joinSplit = prefs.getBoolean("join_split", true),
                gridStatic = prefs.getBoolean("grid_static", false),
                gridLevel = prefs.getInt("grid_level", 1).coerceIn(0, GRID_LEVELS.size - 1),
                backgroundDark = background("background_dark", BACKGROUND_DARK_GRAY),
                backgroundLight = background("background_light", BACKGROUND_LIGHT_GRAY),
                twoAreas = prefs.getBoolean("two_areas", false),
            )
            layersRead = true
        }
        return layersFlow
    }

    fun setMarkLine(context: Context, on: Boolean) = setLayers(context, layers(context).value.copy(markLine = on))

    fun setLiquidations(context: Context, on: Boolean) = setLayers(context, layers(context).value.copy(liquidations = on))

    fun setCompactDetects(context: Context, on: Boolean) =
        setLayers(context, layers(context).value.copy(compactDetects = on))

    fun setSession(context: Context, session: String) = setLayers(context, layers(context).value.copy(session = session))

    fun setJoinSplit(context: Context, on: Boolean) = setLayers(context, layers(context).value.copy(joinSplit = on))

    fun setGridStatic(context: Context, on: Boolean) = setLayers(context, layers(context).value.copy(gridStatic = on))

    fun setGridLevel(context: Context, level: Int) =
        setLayers(context, layers(context).value.copy(gridLevel = level.coerceIn(0, GRID_LEVELS.size - 1)))

    /** The chart's background on one of the two themes. */
    fun setBackground(context: Context, light: Boolean, background: String) {
        val now = layers(context).value
        setLayers(context, if (light) now.copy(backgroundLight = background) else now.copy(backgroundDark = background))
    }

    fun setTwoAreas(context: Context, on: Boolean) = setLayers(context, layers(context).value.copy(twoAreas = on))

    private fun setLayers(context: Context, layers: ChartLayers) {
        prefsOf(context, FILE).edit()
            .putBoolean("mark_line", layers.markLine)
            .putBoolean("liquidations", layers.liquidations)
            .putBoolean("compact_detects", layers.compactDetects)
            .putString("session", layers.session)
            .putBoolean("join_split", layers.joinSplit)
            .putBoolean("grid_static", layers.gridStatic)
            .putInt("grid_level", layers.gridLevel)
            .putString("background_dark", layers.backgroundDark)
            .putString("background_light", layers.backgroundLight)
            .putBoolean("two_areas", layers.twoAreas)
            .apply()
        layersFlow.value = layers
    }

    /**
     * When the chart's trading session began, as [ChartLayers.session] has it: the day's start
     * at the widget's day end, the month's first day at that time, or the start of everything
     * the report keeps (a year at most).
     */
    fun sessionStartMs(context: Context, now: Long): Long {
        return when (layers(context).value.session) {
            SESSION_MONTH -> WidgetFeed.monthStartMs(context, now)
            SESSION_NEVER -> 1L
            else -> WidgetFeed.dayStartMs(context, now)
        }
    }

    /** The terminal's own default order sizes. */
    val defaultSizes: List<Double> = listOf(50.0, 100.0, 250.0, 500.0, 1000.0, 2500.0)
    val defaultTakes: List<Double> = listOf(0.5, 1.0, 2.0, 3.0, 5.0, 10.0)

    /** The scale menu, in its order; 0 stands for "Авто". */
    val scaleChoices: List<Double> =
        listOf(0.0, 2.0, 5.0, 10.0, 20.0, 30.0, 50.0, 100.0, 200.0, 500.0, 1000.0)

    const val DEFAULT_SPAN_MS: Long = 600_000L

    /** The stop loss slider's range, percent from the entry. */
    const val STOP_MIN = 0.1
    const val STOP_MAX = 20.0

    /**
     * The settings of the chart in [area]: 0 is the chart, 1 the second working area's chart on
     * a tablet. The second keeps its own — its order size and take, its scale, its mode — so a
     * choice made in one area never changes what the other one trades with; until it has been
     * changed it starts from the first one's.
     */
    fun load(context: Context, area: Int = 0): ChartSettings {
        val prefs = prefsOf(context, FILE)
        val own = if (area > 0 && prefs.getBoolean("${AREA_PREFIX}set", false)) AREA_PREFIX else ""
        return ChartSettings(
            sizes = six(prefs.getString("${own}sizes", null), defaultSizes),
            sizeSel = prefs.getInt("${own}size_sel", 2).coerceIn(0, 5),
            takes = six(prefs.getString("${own}takes", null), defaultTakes),
            takeSel = prefs.getInt("${own}take_sel", 1).coerceIn(0, 5),
            scalePct = prefs.getFloat("${own}scale_pct", 0f).toDouble().coerceAtLeast(0.0),
            spanMs = prefs.getLong("${own}span_ms", DEFAULT_SPAN_MS),
            cursorMode = prefs.getBoolean("${own}cursor_mode", false),
            spotSingleTap = prefs.getBoolean("${own}spot_single_tap", false),
            stopOn = prefs.getBoolean("${own}stop_on", false),
            stopPct = prefs.getFloat("${own}stop_pct", 2f).toDouble().coerceIn(STOP_MIN, STOP_MAX),
        )
    }

    fun save(context: Context, settings: ChartSettings, area: Int = 0) {
        val own = if (area > 0) AREA_PREFIX else ""
        val edit = prefsOf(context, FILE).edit()
        if (area > 0) edit.putBoolean("${AREA_PREFIX}set", true)
        edit
            .putString("${own}sizes", settings.sizes.joinToString(";"))
            .putInt("${own}size_sel", settings.sizeSel)
            .putString("${own}takes", settings.takes.joinToString(";"))
            .putInt("${own}take_sel", settings.takeSel)
            .putFloat("${own}scale_pct", settings.scalePct.toFloat())
            .putLong("${own}span_ms", settings.spanMs)
            .putBoolean("${own}cursor_mode", settings.cursorMode)
            .putBoolean("${own}spot_single_tap", settings.spotSingleTap)
            .putBoolean("${own}stop_on", settings.stopOn)
            .putFloat("${own}stop_pct", settings.stopPct.toFloat())
            .apply()
    }

    /** Before the keys of the second working area's chart. */
    private const val AREA_PREFIX = "area2_"

    /**
     * A take profit on the grid the core keeps: 0.02% steps up to 2%, whole percents up to 100%,
     * tens up to 900%. The core confirms only such a value, and the order waits for it.
     */
    fun snapTake(pct: Double): Double = when {
        pct <= 2.0 -> ((pct * 50.0).roundToLong() / 50.0).coerceAtLeast(0.02)
        pct <= 100.0 -> pct.roundToLong().toDouble()
        else -> ((pct / 10.0).roundToLong() * 10.0).coerceAtMost(900.0)
    }

    /** Six positive numbers out of a stored list; a value that does not read keeps its default. */
    private fun six(stored: String?, defaults: List<Double>): List<Double> {
        val parts = stored?.split(';').orEmpty()
        return List(6) { index ->
            parts.getOrNull(index)?.toDoubleOrNull()?.takeIf { it > 0.0 && it.isFinite() }
                ?: defaults[index]
        }
    }
}
