package email.merle.android.list

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.android.design.Mark
import email.merle.android.design.counted
import email.merle.android.session.Link
import email.merle.android.session.SessionUiState

/** The mailbox's name, which opens the other mailboxes, whose it is, and how far along it is. */
@Composable
fun MailboxHeading(state: MailListUiState, session: SessionUiState, choose: () -> Unit) = Column(
    Modifier.padding(start = 12.dp, top = 8.dp, end = 12.dp, bottom = 4.dp).clip(MaterialTheme.shapes.large)
        .clickable(!state.isSelecting, stringResource(R.string.choose_mailbox), Role.Button, onClick = choose)
        .padding(horizontal = 12.dp, vertical = 4.dp),
) {
    Row(Modifier.heightIn(min = 48.dp), Arrangement.spacedBy(8.dp), Alignment.CenterVertically) {
        Text(state.title, Modifier.semantics { heading() }, style = MaterialTheme.typography.headlineLarge)
        Mark(R.drawable.ic_chevron_down, MaterialTheme.colorScheme.onSurfaceVariant, size = 24.dp)
    }
    val getting = state.shown.firstNotNullOfOrNull { session.link(it.id) as? Link.GettingMail }
    val shown = if (getting != null) stringResource(R.string.getting_count, getting.stored.counted, getting.total.counted) else state.status
    Text(shown, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
}

private val MailListUiState.title: String
    @Composable get() = when (place) {
        Place.MAIL -> folder?.title ?: stringResource(R.string.inbox)
        Place.SNOOZED -> stringResource(R.string.snoozed)
        Place.SCHEDULED -> stringResource(R.string.scheduled)
    }

/** "All accounts", or the address of the one shown; null while there is only one. */
val MailListUiState.whose: String?
    @Composable get() = when {
        accounts.size < 2 -> null
        showsAll -> stringResource(R.string.all_accounts)
        else -> account?.person?.email
    }

/** "All accounts, 14 unread, updated 08:49", or "2 waiting". */
private val MailListUiState.status: String
    @Composable get() {
        val status = when (place) {
            Place.MAIL -> mailboxes.status
            Place.SNOOZED -> waiting(snoozedCount)
            Place.SCHEDULED -> waiting(scheduledCount.toULong())
        }
        // What is scheduled is never one account's alone.
        val whose = whose?.takeIf { place != Place.SCHEDULED && status.isNotEmpty() } ?: return status
        return stringResource(R.string.whose_status, whose, status)
    }

@Composable
private fun waiting(count: ULong) = if (count == 0uL) "" else stringResource(R.string.waiting_count, count.counted)
