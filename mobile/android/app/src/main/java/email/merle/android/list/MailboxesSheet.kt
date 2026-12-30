package email.merle.android.list

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.material3.ListItemDefaults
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

/** The desktop's order; the user's own folders come last, as the store has them. */
private val order =
    listOf(FolderRole.INBOX, FolderRole.SENT, FolderRole.DRAFTS, FolderRole.ARCHIVE, FolderRole.JUNK, FolderRole.TRASH, FolderRole.OTHER)

@Composable
fun MailboxesSheet(folders: List<Folder>, selected: Folder?, close: () -> Unit, choose: (Folder) -> Unit) = BottomSheet(stringResource(R.string.mailboxes), close) {
    Column(verticalArrangement = Arrangement.spacedBy(ListItemDefaults.SegmentedGap)) {
        folders.sortedBy { order.indexOf(it.role) }.forEachIndexed { position, folder ->
            val unread = stringResource(R.string.unread_count, folder.unread.toString())
            SegmentedListItem(
                selected = folder.id == selected?.id,
                onClick = {
                    choose(folder)
                    close()
                },
                shapes = ListItemDefaults.segmentedShapes(position, folders.size),
                modifier = Modifier.fillMaxWidth(),
                leadingContent = { Mark(folder.icon, LocalContentColor.current) },
                trailingContent = if (folder.unread == 0uL) null else ({
                    Text(folder.unread.toString(), Modifier.semantics { contentDescription = unread }, style = MaterialTheme.typography.labelLarge)
                }),
            ) { Text(folder.title) }
        }
    }
}
