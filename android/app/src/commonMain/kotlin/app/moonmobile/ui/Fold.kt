package app.moonmobile.ui

import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.sp

/**
 * The arrow of a row that folds: ▾ open, ▸ folded.
 *
 * One size and one colour wherever something folds — a core group, a folder of strategies, a
 * section of a strategy, an exchange in the accounts — so the thing to press looks the same
 * everywhere. Larger than the text beside it and in the accent colour: at the text's own size
 * and dimmed it was easy to miss.
 */
@Composable
internal fun FoldArrow(open: Boolean, modifier: Modifier = Modifier, color: Color = Palette.accent) {
    Text(
        if (open) "▾" else "▸",
        fontSize = FOLD_ARROW_SIZE,
        // The line no taller than the glyph: the row it sits in keeps the height of its text.
        lineHeight = FOLD_ARROW_SIZE,
        color = color,
        modifier = modifier,
    )
}

private val FOLD_ARROW_SIZE = 24.sp
