package email.merle.android.list

import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.DpOffset
import androidx.compose.ui.unit.dp
import email.merle.android.design.Mark
import email.merle.android.design.SheetItem

/** The [choices] over what they are for: a row that is held, or a button. They are as far [inwards] as its text. */
@Composable
fun RowMenu(isOpen: Boolean, choices: List<SheetItem>, inwards: Dp = 0.dp, close: () -> Unit) = DropdownMenu(
    isOpen,
    close,
    offset = DpOffset(inwards, 0.dp),
    shape = MaterialTheme.shapes.medium,
    containerColor = MaterialTheme.colorScheme.surfaceContainerHigh,
) {
    for (choice in choices) {
        DropdownMenuItem({ Text(choice.text) }, {
            close()
            choice.pick()
        }, leadingIcon = { Mark(choice.icon, MaterialTheme.colorScheme.onSurfaceVariant) })
    }
}

/** The same for TalkBack. */
val List<SheetItem>.spoken: List<CustomAccessibilityAction>
    get() = map { CustomAccessibilityAction(it.text) { it.pick(); true } }
