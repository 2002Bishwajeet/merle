package email.merle.android.list

import androidx.compose.runtime.Composable
import androidx.compose.ui.res.stringResource
import email.merle.android.R
import email.merle.android.data.shown
import email.merle.android.session.Link
import email.merle.android.session.trouble

/** Why no new mail comes in, above the list; nothing while it does. */
@Composable
fun SyncNotice(link: Link, signInAgain: () -> Unit) {
    val reason = link.trouble ?: return
    StandingNotice(reason.shown, stringResource(R.string.sign_in_again).takeIf { link is Link.Refused }, signInAgain)
}
