package app.moonmobile.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.dp
import app.moonmobile.text.tr

/**
 * What a line of «Что нового» is: its mark at the start of the line in changelog.txt, and the
 * coloured circle the release notes on GitHub and in the update prompt carry instead.
 */
internal enum class ChangeKind(val mark: String, val emoji: String, private val titleRu: String) {
    NEW("+", "🟢", "Новое"),
    CHANGED("~", "🔵", "Изменено"),
    FIXED("!", "🟠", "Исправлено"),
    SECURITY("#", "🟣", "Безопасность"),
    ;

    val title: String get() = tr(titleRu)
}

internal val ChangeKind.color: Color
    get() = when (this) {
        ChangeKind.NEW -> if (Palette.light) Color(0xFF1E8A52) else Color(0xFF4FC38A)
        ChangeKind.CHANGED -> if (Palette.light) Color(0xFF2F6FD0) else Color(0xFF5EA3F2)
        ChangeKind.FIXED -> if (Palette.light) Color(0xFFD9730D) else Color(0xFFF29A4A)
        ChangeKind.SECURITY -> if (Palette.light) Color(0xFF8E44C9) else Color(0xFFB98AF0)
    }

/** A line's kind and its text without the mark; a line of older versions (`• …`) has no kind. */
internal fun parseChange(line: String): Pair<ChangeKind?, String> {
    val text = line.trim()
    for (kind in ChangeKind.entries) {
        for (prefix in listOf(kind.mark + " ", kind.emoji + " ")) {
            if (text.startsWith(prefix)) return kind to text.removePrefix(prefix).trim()
        }
    }
    return null to text.removePrefix("•").trim()
}

/** One line of «Что нового»: its colour mark, then the text. */
@Composable
internal fun ChangeLine(line: String) {
    val (kind, text) = parseChange(line)
    Row(verticalAlignment = Alignment.Top) {
        Box(
            modifier = Modifier
                .padding(top = 5.dp)
                .size(8.dp)
                .background(kind?.color ?: Palette.textDim, CircleShape),
        )
        Spacer(Modifier.width(8.dp))
        Text(text, style = MaterialTheme.typography.bodySmall, color = Palette.text)
    }
}

/** What the colours mean, above the list. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun ChangeLegend(modifier: Modifier = Modifier) {
    FlowRow(
        modifier = modifier,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        for (kind in ChangeKind.entries) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Box(modifier = Modifier.size(8.dp).background(kind.color, CircleShape))
                Spacer(Modifier.width(5.dp))
                Text(kind.title, style = MaterialTheme.typography.labelMedium, color = Palette.textDim)
            }
        }
    }
}
