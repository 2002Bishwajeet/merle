package email.merle.android.design

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.size
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.BlendMode
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.CompositingStrategy
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.unit.dp

/** The waves on a key's card, as in the desktop's key-waves.svg. */
@Composable
fun Waves(modifier: Modifier = Modifier) {
    val ink = MaterialTheme.colorScheme.primary
    val fade = Brush.horizontalGradient(0f to Color.Transparent, 0.7f to Color.Black)
    Canvas(
        modifier.fillMaxWidth().height(52.dp)
            .graphicsLayer(alpha = 0.5f, compositingStrategy = CompositingStrategy.Offscreen)
            .drawWithContent {
                drawContent()
                drawRect(fade, blendMode = BlendMode.DstIn)
            },
    ) {
        repeat(3) { line ->
            val y = (10 + 16 * line).dp.toPx()
            val half = 27.dp.toPx()
            var at = Offset(if (line == 1) -half else 0f, y)
            var rise = -9.dp.toPx()
            val wave = Path().apply { moveTo(at.x, at.y) }
            while (at.x < size.width) {
                wave.quadraticTo(at.x + half / 2, y + rise, at.x + half, y)
                at = Offset(at.x + half, y)
                rise = -rise
            }
            drawPath(wave, ink, style = Stroke(1.25.dp.toPx()))
        }
    }
}
