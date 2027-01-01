package email.merle.android.list

import androidx.compose.material3.ListItemShapes
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.CustomAccessibilityAction
import email.merle.android.R
import email.merle.core.Chosen
import email.merle.core.ThreadSummary

/**
 * A conversation of the list, which opens, is selected by holding it, and is swiped to do something with it. [offered] is
 * what its mailbox allows, and [isSelected] is null while nothing is being selected.
 */
@Composable
fun ConversationRow(
    chosen: Chosen,
    thread: ThreadSummary?,
    offered: Offered,
    isSelected: Boolean?,
    isEnabled: Boolean,
    shapes: ListItemShapes,
    modifier: Modifier,
    openMailboxes: () -> Unit,
    onAction: (MailListAction) -> Unit,
) {
    val isUnread = thread?.unread ?: true
    val isStarred = thread?.starred == true
    val can = if (isSelected == null) offered.actions else emptyList()
    val perform = { action: RowAction -> onAction(MailListAction.Perform(action, listOf(chosen))) }
    val swipe = { action: RowAction -> if (action in can) Swipe(action.iconFor(isUnread, isStarred), action == RowAction.ARCHIVE || action == RowAction.DELETE) { perform(action) } else null }
    val select = { onAction(MailListAction.Select(chosen)) }
    val spoken = if (isSelected != null) emptyList() else {
        val selecting = CustomAccessibilityAction(stringResource(R.string.select)) { select(); true }
        listOf(selecting) + can.map { action -> CustomAccessibilityAction(stringResource(action.labelFor(isUnread, isStarred))) { perform(action); true } }
    }
    val leading = swipe(offered.swipes.leading)
    SwipeRow(leading, swipe(offered.swipes.trailing), if (isSelected == null && leading == null) modifier.draggedFromStart(openMailboxes) else modifier) {
        ThreadRow(thread, shapes, isEnabled = isEnabled, isSelected = isSelected, hold = select, actions = spoken) {
            onAction(if (isSelected != null) MailListAction.Toggle(chosen) else MailListAction.Open(chosen))
        }
    }
}
