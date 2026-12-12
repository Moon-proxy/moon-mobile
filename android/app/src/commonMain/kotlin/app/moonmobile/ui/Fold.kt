package app.moonmobile.ui

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.size
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.unit.dp

/**
 * The arrow of a row that folds or opens: pointing down while open, to the right while folded.
 *
 * One size and one colour wherever something folds or leads further — a core group, a core in
 * the strategies, a folder of strategies, a section of a strategy, an exchange in the accounts —
 * so the thing to press looks the same everywhere. Drawn, not a letter: the triangle of a font
 * comes out a third the size of its line and differs from phone to phone, and it was easy to
 * miss. This one is as long as a line of text is tall, in the accent colour.
 */
@Composable
internal fun FoldArrow(open: Boolean, modifier: Modifier = Modifier, color: Color = Palette.accent) {
    Canvas(modifier.size(FOLD_ARROW_BOX)) {
        val (w, h) = size.width to size.height
        val arrow = Path().apply {
            if (open) {
                moveTo(w * 0.14f, h * 0.30f)
                lineTo(w * 0.86f, h * 0.30f)
                lineTo(w * 0.50f, h * 0.80f)
            } else {
                moveTo(w * 0.30f, h * 0.14f)
                lineTo(w * 0.30f, h * 0.86f)
                lineTo(w * 0.80f, h * 0.50f)
            }
            close()
        }
        drawPath(arrow, color)
    }
}

/** The square the arrow is drawn in; the arrow itself is about 20 by 14 dp. */
private val FOLD_ARROW_BOX = 28.dp
