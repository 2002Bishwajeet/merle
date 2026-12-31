package email.merle.android.list

import androidx.annotation.DrawableRes
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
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
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.android.design.BottomSheet
import email.merle.android.design.Mark
import email.merle.android.design.SheetHeading
import email.merle.android.design.SheetItem
import email.merle.android.design.SheetItems
import email.merle.core.Folder
import email.merle.core.FolderRole

/** The mailboxes of the account shown, or of every account: the Inboxes together, then each account's own. */
@Composable
fun MailboxesSheet(state: MailListUiState, close: () -> Unit, choose: (MailListAction) -> Unit) = BottomSheet(stringResource(R.string.mailboxes), close) {
    if (state.scope == null) {
        Mailboxes(listOf(everyInbox(state)) + waiting(state), choose)
        for (account in state.accounts) {
            val its = state.folders.filter { it.account == account.id }
            // Before its first sync it has none.
            if (its.isEmpty()) continue
            SheetHeading(account.person.email, Modifier.padding(top = 16.dp))
            Mailboxes(its.map { mailbox(state, it) }, choose)
        }
    } else {
        Mailboxes(state.folders.filter { it.account == state.scope }.flatMap { folder -> listOf(mailbox(state, folder)) + if (folder.role == FolderRole.INBOX) waiting(state) else emptyList() }, choose)
    }
    SheetItems(listOf(SheetItem(R.drawable.ic_tag, stringResource(R.string.inbox_tabs_more)) { choose(MailListAction.OpenTabs) }), Modifier.padding(top = 16.dp))
}

private class Mailbox(val title: String, @param:DrawableRes val icon: Int, val count: String, val spokenCount: String, val isSelected: Boolean, val action: MailListAction)

@Composable
private fun mailbox(state: MailListUiState, folder: Folder): Mailbox {
    val unread = folder.unread.toString()
    return Mailbox(folder.title, folder.icon, unread, stringResource(R.string.unread_count, unread), state.place == Place.MAIL && folder.id == state.folder?.id, MailListAction.ChooseFolder(folder))
}

@Composable
private fun everyInbox(state: MailListUiState): Mailbox {
    val unread = state.inboxes(null).sumOf(Folder::unread).toString()
    return Mailbox(stringResource(R.string.inbox), R.drawable.ic_inbox, unread, stringResource(R.string.unread_count, unread), state.place == Place.MAIL && state.folder == null, MailListAction.ChooseAccount(null))
}

/** What isn't in its place until a time, while there is any or it is open. */
@Composable
private fun waiting(state: MailListUiState): List<Mailbox> {
    val snoozed = Triple(Place.SNOOZED, R.string.snoozed to R.drawable.ic_alarm_clock, state.snoozedCount.toString())
    val scheduled = Triple(Place.SCHEDULED, R.string.scheduled to R.drawable.ic_calendar_clock, state.scheduledCount.toString())
    return listOf(snoozed, scheduled).filter { (place, _, count) -> count != "0" || state.place == place }.map { (place, look, count) ->
        Mailbox(stringResource(look.first), look.second, count, stringResource(R.string.waiting_count, count), state.place == place, MailListAction.OpenPlace(place))
    }
}

@Composable
private fun Mailboxes(all: List<Mailbox>, choose: (MailListAction) -> Unit) = Column(verticalArrangement = Arrangement.spacedBy(ListItemDefaults.SegmentedGap)) {
    all.forEachIndexed { position, mailbox -> MailboxRow(mailbox, ListItemDefaults.segmentedShapes(position, all.size)) { choose(mailbox.action) } }
}

@Composable
private fun MailboxRow(mailbox: Mailbox, shapes: ListItemShapes, choose: () -> Unit) = SegmentedListItem(
    selected = mailbox.isSelected,
    onClick = choose,
    shapes = shapes,
    modifier = Modifier.fillMaxWidth(),
    leadingContent = { Mark(mailbox.icon, LocalContentColor.current) },
    trailingContent = if (mailbox.count == "0") null else ({
        Text(mailbox.count, Modifier.semantics { contentDescription = mailbox.spokenCount }, style = MaterialTheme.typography.labelLarge)
    }),
) { Text(mailbox.title) }
