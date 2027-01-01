package email.merle.android.list

import androidx.compose.foundation.layout.Box
import androidx.compose.material3.ListItemShapes
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.android.design.ItemsMenu
import email.merle.android.design.SheetItem
import email.merle.android.design.spoken
import email.merle.android.design.timeOrDay
import email.merle.core.Chosen
import email.merle.core.SnoozedThread

/** A snoozed conversation: it opens, comes back to its [folder] now, or waits for another time. */
@Composable
fun SnoozedRow(snoozed: SnoozedThread, folder: String, shapes: ListItemShapes, modifier: Modifier, onAction: (MailListAction) -> Unit) = Box(modifier) {
    var isOpen by remember { mutableStateOf(false) }
    val chosen = snoozed.chosen
    val back = SheetItem(R.drawable.ic_inbox, stringResource(R.string.back_now, folder)) { onAction(MailListAction.Unsnooze(chosen)) }
    val change = SheetItem(R.drawable.ic_alarm_clock, stringResource(R.string.change_time)) { onAction(MailListAction.Perform(RowAction.SNOOZE, listOf(chosen))) }
    val choices = listOf(back, change)
    SwipeRow(Swipe(change.icon, takesAway = false, change.pick), Swipe(back.icon, takesAway = true, back.pick), Modifier) {
        ThreadRow(snoozed.row, shapes, time = snoozed.row.date?.let { timeOrDay(it) }.orEmpty(), hold = { isOpen = true }, actions = choices.spoken) {
            onAction(MailListAction.Open(chosen))
        }
    }
    ItemsMenu(isOpen, listOf(choices), inwards = 16.dp) { isOpen = false }
}

val SnoozedThread.chosen get() = Chosen(folder, row.id)
