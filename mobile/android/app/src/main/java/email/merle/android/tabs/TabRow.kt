package email.merle.android.tabs

import androidx.compose.foundation.gestures.detectVerticalDragGestures
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.IconButtonDefaults
import androidx.compose.material3.ListItemShapes
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.SegmentedListItem
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.customActions
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.android.design.Mark
import email.merle.android.design.counted
import email.merle.core.TabSettings

/** What dragging a row by its grip does: how far it went since the last call, and that it was let go of. */
class Dragging(val by: (Float) -> Unit, val end: () -> Unit)

/** A tab, what it takes and how much it has. All but Primary can be dragged and hidden. */
@Composable
fun TabRow(tab: TabSettings, shapes: ListItemShapes, moves: List<CustomAccessibilityAction>, dragging: Dragging, modifier: Modifier, hide: () -> Unit, open: () -> Unit) {
    val colors = MaterialTheme.colorScheme
    val about = if (tab.hidden) stringResource(R.string.tab_hidden) else pluralStringResource(R.plurals.conversations, tab.conversations.toInt(), tab.conversations.counted)
    val spoken = listOf(tab.name, tab.takes, about).joinToString()
    SegmentedListItem(
        onClick = open,
        shapes = shapes,
        modifier = modifier.fillMaxWidth().semantics {
            contentDescription = spoken
            if (moves.isNotEmpty()) customActions = moves
        },
        leadingContent = { if (tab.isPrimary) Box(Modifier.width(24.dp)) else Grip(dragging) },
        trailingContent = {
            Row(verticalAlignment = Alignment.CenterVertically) {
                if (!tab.hidden && tab.conversations > 0uL) Text(tab.conversations.counted, Modifier.clearAndSetSemantics {}, style = MaterialTheme.typography.labelLarge, color = colors.onSurfaceVariant)
                if (!tab.isPrimary) {
                    IconButton(hide, IconButtonDefaults.shapes()) {
                        Icon(
                            painterResource(if (tab.hidden) R.drawable.ic_eye_off else R.drawable.ic_eye),
                            stringResource(if (tab.hidden) R.string.show_name else R.string.hide_name, tab.name),
                            tint = colors.onSurfaceVariant,
                        )
                    }
                }
                Mark(R.drawable.ic_chevron_right, colors.onSurfaceVariant, size = 18.dp)
            }
        },
        supportingContent = { Text(tab.takes, Modifier.clearAndSetSemantics {}) },
        verticalAlignment = Alignment.CenterVertically,
    ) { Text(tab.name, Modifier.clearAndSetSemantics {}) }
}

@Composable
private fun Grip(dragging: Dragging) {
    val now by rememberUpdatedState(dragging)
    val drag = Modifier.pointerInput(Unit) {
        detectVerticalDragGestures(onDragEnd = { now.end() }, onDragCancel = { now.end() }) { change, by ->
            change.consume()
            now.by(by)
        }
    }
    Box(drag.size(width = 24.dp, height = 48.dp), Alignment.Center) { Mark(R.drawable.ic_grip_vertical, MaterialTheme.colorScheme.onSurfaceVariant, size = 20.dp) }
}
