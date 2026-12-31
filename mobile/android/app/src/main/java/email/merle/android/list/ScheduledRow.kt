package email.merle.android.list

import androidx.annotation.DrawableRes
import androidx.compose.foundation.layout.Box
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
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
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.unit.DpOffset
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.android.design.Mark
import email.merle.android.design.SendLaterSheet
import email.merle.core.ThreadSummary

/** A message that waits to be sent: it opens to be written on, and can go now, at another time or not at all, unless it [isLeaving]. */
@Composable
fun ScheduledRow(message: ThreadSummary, isLeaving: Boolean, shapes: ListItemShapes, modifier: Modifier, onAction: (MailListAction) -> Unit) = Box(modifier) {
    var isOpen by remember { mutableStateOf(false) }
    var picksTime by rememberSaveable { mutableStateOf(false) }
    var asksToDelete by rememberSaveable { mutableStateOf(false) }
    val choices = if (isLeaving) emptyList() else listOf(
        Choice(R.drawable.ic_send, stringResource(R.string.send_now)) { onAction(MailListAction.SendNow(message.id)) },
        Choice(R.drawable.ic_calendar_clock, stringResource(R.string.change_time)) { picksTime = true },
        Choice(R.drawable.ic_trash, stringResource(R.string.delete)) { asksToDelete = true },
    )
    ThreadRow(
        message,
        shapes,
        archive = null,
        isEnabled = !isLeaving,
        more = { isOpen = true },
        actions = choices.map { CustomAccessibilityAction(it.words) { it.choose(); true } },
    ) { onAction(MailListAction.OpenDraft(message.id)) }
    DropdownMenu(isOpen && !isLeaving, { isOpen = false }, offset = DpOffset(16.dp, 0.dp), shape = MaterialTheme.shapes.medium, containerColor = MaterialTheme.colorScheme.surfaceContainerHigh) {
        for (choice in choices) {
            DropdownMenuItem({ Text(choice.words) }, {
                isOpen = false
                choice.choose()
            }, leadingIcon = { Mark(choice.icon, MaterialTheme.colorScheme.onSurfaceVariant) })
        }
    }
    if (picksTime) {
        SendLaterSheet({ picksTime = false }) {
            picksTime = false
            onAction(MailListAction.Reschedule(message.id, it))
        }
    }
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

private class Choice(@param:DrawableRes val icon: Int, val words: String, val choose: () -> Unit)
