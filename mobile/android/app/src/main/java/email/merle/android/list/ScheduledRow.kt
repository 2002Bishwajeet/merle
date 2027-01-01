package email.merle.android.list

import androidx.compose.foundation.layout.Box
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.ListItemShapes
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.android.design.ItemsMenu
import email.merle.android.design.SendLaterMenu
import email.merle.android.design.SheetItem
import email.merle.android.design.spoken
import email.merle.core.ThreadSummary

/** A message that waits to be sent: it opens to be written on, and can go now, at another time or not at all, unless it [isLeaving]. */
@Composable
fun ScheduledRow(message: ThreadSummary, isLeaving: Boolean, shapes: ListItemShapes, modifier: Modifier, onAction: (MailListAction) -> Unit) = Box(modifier) {
    var isOpen by remember { mutableStateOf(false) }
    var picksTime by rememberSaveable { mutableStateOf(false) }
    var asksToDelete by rememberSaveable { mutableStateOf(false) }
    val choices = if (isLeaving) emptyList() else listOf(
        SheetItem(R.drawable.ic_send, stringResource(R.string.send_now)) { onAction(MailListAction.SendNow(message.id)) },
        SheetItem(R.drawable.ic_calendar_clock, stringResource(R.string.change_time)) { picksTime = true },
        SheetItem(R.drawable.ic_trash, stringResource(R.string.delete)) { asksToDelete = true },
    )
    ThreadRow(
        message,
        shapes,
        isEnabled = !isLeaving,
        hold = { isOpen = true },
        actions = choices.spoken,
    ) { onAction(MailListAction.OpenDraft(message.id)) }
    ItemsMenu(isOpen && !isLeaving, listOf(choices), inwards = 16.dp) { isOpen = false }
    SendLaterMenu(picksTime && !isLeaving, { picksTime = false }) { onAction(MailListAction.Reschedule(message.id, it)) }
    if (asksToDelete) {
        AlertDialog(
            onDismissRequest = { asksToDelete = false },
            title = { Text(stringResource(R.string.delete_scheduled_title)) },
            text = { Text(stringResource(R.string.delete_scheduled_line)) },
            confirmButton = {
                TextButton({
                    asksToDelete = false
                    onAction(MailListAction.DeleteScheduled(message.id))
                }, colors = ButtonDefaults.textButtonColors(contentColor = MaterialTheme.colorScheme.error)) { Text(stringResource(R.string.delete_message)) }
            },
            dismissButton = { TextButton({ asksToDelete = false }) { Text(stringResource(R.string.cancel)) } },
        )
    }
}
