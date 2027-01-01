package email.merle.android.list

import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.input.pointer.positionChange
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.unit.LayoutDirection
import kotlin.math.abs

/** Does [act] for a drag from the start of a row that has nothing to do there, but would hold it up all the same. */
@Composable
fun Modifier.draggedFromStart(act: () -> Unit): Modifier {
    val latest by rememberUpdatedState(act)
    val way = if (LocalLayoutDirection.current == LayoutDirection.Ltr) 1 else -1
    return pointerInput(way) {
        awaitEachGesture {
            val finger = awaitFirstDown(requireUnconsumed = false, PointerEventPass.Initial).id
            var moved = Offset.Zero
            var isTaken = false
            while (true) {
                // Before the row hears of it.
                val change = awaitPointerEvent(PointerEventPass.Initial).changes.firstOrNull { it.id == finger && it.pressed } ?: break
                moved += change.positionChange()
                if (!isTaken && moved.getDistance() > viewConfiguration.touchSlop) {
                    if (moved.x * way <= abs(moved.y)) break
                    isTaken = true
                    latest()
                }
                if (isTaken) change.consume()
            }
        }
    }
}
