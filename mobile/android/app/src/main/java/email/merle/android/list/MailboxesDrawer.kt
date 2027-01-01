package email.merle.android.list

import androidx.annotation.DrawableRes
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.DrawerState
import androidx.compose.material3.DrawerValue
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalDrawerSheet
import androidx.compose.material3.NavigationDrawerItem
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.android.design.Mark
import email.merle.core.Folder
import email.merle.core.FolderRole

private val WIDTH = 320.dp

/**
 * The mailboxes beside the list, which come in from its start: with a swipe, or the button over the list. Of the account
 * shown, or of every account: the Inboxes together, then each account's own.
 */
@Composable
fun MailboxesDrawer(drawer: DrawerState, state: MailListUiState, choose: (MailListAction) -> Unit) = ModalDrawerSheet(
    drawer,
    Modifier.width(WIDTH),
    drawerContainerColor = MaterialTheme.colorScheme.surfaceContainerLow,
) {
    val hidden = with(LocalDensity.current) { -WIDTH.toPx() }
    val isSeen by remember(drawer, hidden) { derivedStateOf { drawer.targetValue == DrawerValue.Open || drawer.currentOffset > hidden + 1 } }
    // Beside the screen it is neither drawn nor read out.
    if (isSeen) Column(Modifier.verticalScroll(rememberScrollState()).padding(12.dp)) { MailboxesOf(state, choose) }
}

@Composable
private fun MailboxesOf(state: MailListUiState, choose: (MailListAction) -> Unit) {
    Text(stringResource(R.string.mailboxes), Modifier.padding(start = 16.dp, top = 8.dp, end = 16.dp, bottom = 12.dp).semantics { heading() }, MaterialTheme.colorScheme.onSurface, style = MaterialTheme.typography.titleLarge)
    if (state.scope == null) {
        Mailboxes(listOf(everyInbox(state)) + waiting(state), choose)
        for (account in state.accounts) {
            val its = state.folders.filter { it.account == account.id }
            // Before its first sync it has none.
            if (its.isEmpty()) continue
            HorizontalDivider(Modifier.padding(vertical = 8.dp), color = MaterialTheme.colorScheme.outlineVariant)
            Text(account.person.email, Modifier.padding(horizontal = 16.dp, vertical = 8.dp).semantics { heading() }, style = MaterialTheme.typography.titleSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            Mailboxes(its.map { mailbox(state, it) }, choose)
        }
    } else {
        Mailboxes(state.folders.filter { it.account == state.scope }.flatMap { folder -> listOf(mailbox(state, folder)) + if (folder.role == FolderRole.INBOX) waiting(state) else emptyList() }, choose)
    }
    HorizontalDivider(Modifier.padding(vertical = 8.dp), color = MaterialTheme.colorScheme.outlineVariant)
    NavigationDrawerItem({ Text(stringResource(R.string.inbox_tabs_more)) }, false, { choose(MailListAction.OpenTabs) }, icon = { Mark(R.drawable.ic_tag, LocalContentColor.current) })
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
private fun Mailboxes(all: List<Mailbox>, choose: (MailListAction) -> Unit) {
    for (mailbox in all) {
        NavigationDrawerItem(
            label = { Text(mailbox.title) },
            selected = mailbox.isSelected,
            onClick = { choose(mailbox.action) },
            icon = { Mark(mailbox.icon, LocalContentColor.current) },
            badge = if (mailbox.count == "0") null else ({ Text(mailbox.count, Modifier.semantics { contentDescription = mailbox.spokenCount }) }),
        )
    }
}
