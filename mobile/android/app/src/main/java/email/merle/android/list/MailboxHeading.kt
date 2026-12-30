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
import email.merle.core.Folder

/** The mailbox's name, which opens the other mailboxes, and how far along it is. */
@Composable
fun MailboxHeading(folder: Folder, link: Link, choose: () -> Unit) = Column(
    Modifier.padding(start = 12.dp, top = 8.dp, end = 12.dp, bottom = 4.dp).clip(MaterialTheme.shapes.large)
        .clickable(onClickLabel = stringResource(R.string.choose_mailbox), role = Role.Button, onClick = choose)
        .padding(horizontal = 12.dp, vertical = 4.dp),
) {
    Row(Modifier.heightIn(min = 48.dp), Arrangement.spacedBy(8.dp), Alignment.CenterVertically) {
        Text(folder.title, Modifier.semantics { heading() }, style = MaterialTheme.typography.headlineLarge)
        Mark(R.drawable.ic_chevron_down, MaterialTheme.colorScheme.onSurfaceVariant, size = 24.dp)
    }
    val status = if (link is Link.GettingMail) stringResource(R.string.getting_count, link.stored.counted, link.total.counted) else folder.status
    Text(status, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
}
