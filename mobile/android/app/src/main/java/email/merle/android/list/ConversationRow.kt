package email.merle.android.list

import androidx.compose.material3.ListItemShapes
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.CustomAccessibilityAction
import email.merle.android.R
import email.merle.core.Chosen

/** A conversation of the list, which opens, is selected by holding it, and is swiped to do something with it. */
@Composable
fun ConversationRow(state: MailListUiState, chosen: Chosen, shapes: ListItemShapes, modifier: Modifier, onAction: (MailListAction) -> Unit) {
    val its = listOf(chosen)
    val places = state.foldersOf(its)
    val offered = if (state.isSelecting) emptyList() else RowAction.entries.filter { state.can(it, places) }
    val perform = { action: RowAction -> onAction(MailListAction.Perform(action, its)) }
    val swipe = { action: RowAction -> if (action in offered) Swipe(state.icon(action, its), action == RowAction.ARCHIVE || action == RowAction.DELETE) { perform(action) } else null }
    val select = { onAction(MailListAction.Select(chosen)) }
    val spoken = if (state.isSelecting) emptyList() else {
        val selecting = CustomAccessibilityAction(stringResource(R.string.select)) { select(); true }
        listOf(selecting) + offered.map { action -> CustomAccessibilityAction(stringResource(state.label(action, its))) { perform(action); true } }
    }
    SwipeRow(swipe(state.swipes.leading), swipe(state.swipes.trailing), modifier) {
        ThreadRow(
            state.rows[chosen],
            shapes,
            isEnabled = !(state.isSelecting && state.isActing),
            isSelected = if (state.isSelecting) chosen in state.selected else null,
            hold = select,
            actions = spoken,
        ) { onAction(if (state.isSelecting) MailListAction.Toggle(chosen) else MailListAction.Open(chosen)) }
    }
}
