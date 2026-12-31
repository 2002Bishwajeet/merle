package email.merle.android.list

import androidx.compose.runtime.Composable
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import email.merle.android.R
import email.merle.android.data.shown
import email.merle.android.session.Link
import email.merle.android.session.SessionUiState
import email.merle.android.session.refusal
import email.merle.android.session.trouble
import email.merle.core.MailAccount

/** Why no new mail of [account] comes in, above the list; nothing while it does. It names the account where there are others. */
@Composable
fun SyncNotice(account: MailAccount, session: SessionUiState, signInAgain: () -> Unit) {
    val refusal = session.refusal(account.id, LocalContext.current)
    if (refusal != null) return RefusedNotice(refusal, signInAgain)
    val link = session.link(account.id)
    val reason = link.trouble?.shown ?: return
    // Without a password the reason names the account itself.
    val isMissing = link is Link.NoPassword
    val words = if (isMissing || session.accounts.size == 1) reason else stringResource(R.string.of_account, account.person.email, reason)
    StandingNotice(words, stringResource(R.string.sign_in_again).takeIf { isMissing }, signInAgain)
}
