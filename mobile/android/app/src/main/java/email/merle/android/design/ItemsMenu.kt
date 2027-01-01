package email.merle.android.design

import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.DpOffset
import androidx.compose.ui.unit.dp

/**
 * The [groups] of what can be done, over what it is for: a row that is held, or a button. They are as far [inwards] as its
 * text, and start with a [note] on all of them.
 */
@Composable
fun ItemsMenu(isOpen: Boolean, groups: List<List<SheetItem>>, inwards: Dp = 0.dp, note: String? = null, close: () -> Unit) = DropdownMenu(
    isOpen,
    close,
    offset = DpOffset(inwards, 0.dp),
    shape = MaterialTheme.shapes.medium,
    containerColor = MaterialTheme.colorScheme.surfaceContainerHigh,
) {
    if (note != null) {
        Text(note, Modifier.padding(horizontal = 12.dp, vertical = 8.dp), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
    groups.filter { it.isNotEmpty() }.forEachIndexed { position, group ->
        if (position > 0) HorizontalDivider(Modifier.padding(vertical = 4.dp), color = MaterialTheme.colorScheme.outlineVariant)
        for (item in group) {
            DropdownMenuItem({ TwoLines(item.text, item.note) }, {
                close()
                item.pick()
            }, enabled = item.isEnabled, leadingIcon = { Mark(item.icon, MaterialTheme.colorScheme.onSurfaceVariant) })
        }
    }
}

/** What a menu's item is, and [note] on it below. */
@Composable
fun TwoLines(text: String, note: String?) = Column(Modifier.padding(vertical = if (note == null) 0.dp else 6.dp)) {
    Text(text)
    if (note != null) Text(note, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
}

/** The same for TalkBack. */
val List<SheetItem>.spoken: List<CustomAccessibilityAction>
    get() = map { CustomAccessibilityAction(it.text) { it.pick(); true } }
