package email.merle.android.signin

import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.LinearWavyProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.android.design.FailureLine
import email.merle.android.design.MainButton
import email.merle.android.design.counted
import email.merle.android.session.Link
import email.merle.android.session.trouble

/** The first sync, which goes on behind the inbox. */
@Composable
fun GettingMailPage(link: Link, openInbox: () -> Unit) = SignInCard(
    step = 3,
    title = stringResource(if (link == Link.InStep) R.string.mail_is_here else R.string.getting_mail),
    picture = R.drawable.art_getting_mail,
    pictureHeight = 232.dp,
) {
    val bar = Modifier.padding(top = 20.dp).fillMaxWidth()
    if (link == Link.Connecting) LinearWavyProgressIndicator(bar)
    if (link is Link.GettingMail) {
        LinearWavyProgressIndicator({ link.stored.toFloat() / link.total.toFloat() }, bar)
        Text(stringResource(R.string.count_of, link.stored.counted, link.total.counted), Modifier.padding(top = 12.dp), style = MaterialTheme.typography.bodyMedium)
    }
    link.trouble?.let { FailureLine(it, Modifier.padding(top = 12.dp)) }
    if (link != Link.InStep) {
        Text(
            stringResource(R.string.can_start_reading),
            Modifier.padding(top = 4.dp),
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
    MainButton(stringResource(R.string.open_inbox), openInbox, Modifier.padding(top = 24.dp))
}
