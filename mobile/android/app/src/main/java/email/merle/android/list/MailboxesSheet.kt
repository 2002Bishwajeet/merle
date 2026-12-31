package email.merle.android.list

import androidx.annotation.DrawableRes
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.ListItemShapes
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.SegmentedListItem
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import email.merle.android.R
import email.merle.android.design.BottomSheet
import email.merle.android.design.Mark
import email.merle.core.Folder
import email.merle.core.FolderRole

/** The mailboxes, with Scheduled among them while something waits in it or it is open. */
@Composable
fun MailboxesSheet(state: MailListUiState, close: () -> Unit, onAction: (MailListAction) -> Unit) = BottomSheet(stringResource(R.string.mailboxes), close) {
    val hasScheduled = state.scheduled.isNotEmpty() || state.isScheduledOpen
    val rows: List<Folder?> = state.folders.flatMap { if (it.role == FolderRole.INBOX && hasScheduled) listOf(it, null) else listOf(it) }
    val choose = { action: MailListAction ->
        onAction(action)
        close()
    }
    Column(verticalArrangement = Arrangement.spacedBy(ListItemDefaults.SegmentedGap)) {
        rows.forEachIndexed { position, folder ->
            val shapes = ListItemDefaults.segmentedShapes(position, rows.size)
            if (folder == null) {
                val count = state.scheduledCount.toString()
                MailboxRow(stringResource(R.string.scheduled), R.drawable.ic_calendar_clock, count, stringResource(R.string.waiting_count, count), state.isScheduledOpen, shapes) { choose(MailListAction.OpenScheduled) }
            } else {
                val count = folder.unread.toString()
                val isSelected = !state.isScheduledOpen && folder.id == state.folder?.id
                MailboxRow(folder.title, folder.icon, count, stringResource(R.string.unread_count, count), isSelected, shapes) { choose(MailListAction.ChooseFolder(folder)) }
            }
        }
    }
}

@Composable
private fun MailboxRow(title: String, @DrawableRes icon: Int, count: String, spokenCount: String, isSelected: Boolean, shapes: ListItemShapes, choose: () -> Unit) = SegmentedListItem(
    selected = isSelected,
    onClick = choose,
    shapes = shapes,
    modifier = Modifier.fillMaxWidth(),
    leadingContent = { Mark(icon, LocalContentColor.current) },
    trailingContent = if (count == "0") null else ({
        Text(count, Modifier.semantics { contentDescription = spokenCount }, style = MaterialTheme.typography.labelLarge)
    }),
) { Text(title) }
