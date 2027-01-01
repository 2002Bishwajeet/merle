package email.merle.android.list

import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.android.design.counted
import email.merle.android.session.Link
import email.merle.android.session.SessionUiState

/** The mailbox's name, whose it is, and how far along it is. */
@Composable
fun MailboxHeading(state: MailListUiState, session: SessionUiState) = Column(Modifier.padding(start = 24.dp, top = 12.dp, end = 24.dp, bottom = 8.dp)) {
    Text(state.title, Modifier.semantics { heading() }, style = MaterialTheme.typography.headlineLarge)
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
