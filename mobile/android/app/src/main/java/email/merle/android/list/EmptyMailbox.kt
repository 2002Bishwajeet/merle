package email.merle.android.list

import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.android.design.Etching
import email.merle.core.FolderRole

/** A mailbox with nothing in it, in the desktop's words and with its etching (crates/app/src/quiet.rs). */
@Composable
fun EmptyMailbox(role: FolderRole, name: String, keepsMail: Boolean) {
    val (headline, line, etching) = when (role) {
        FolderRole.INBOX -> Triple(R.string.quiet_inbox, R.string.quiet_inbox_kept.takeIf { keepsMail }, "birds")
        FolderRole.SENT -> Triple(R.string.quiet_sent, R.string.quiet_sent_line, "arch")
        FolderRole.DRAFTS -> Triple(R.string.quiet_drafts, R.string.quiet_drafts_line, "tracery")
        FolderRole.ARCHIVE -> Triple(R.string.quiet_archive, R.string.quiet_archive_line, "towers")
        FolderRole.JUNK -> Triple(R.string.quiet_junk, R.string.quiet_junk_line, "stryge")
        FolderRole.TRASH -> Triple(R.string.quiet_trash, R.string.quiet_trash_line, "smoke")
        FolderRole.OTHER -> Triple(R.string.quiet_other, null, null)
    }
    Quiet(if (role == FolderRole.OTHER) stringResource(headline, name) else stringResource(headline), line?.let { stringResource(it) }, etching)
}

@Composable
fun EmptyScheduled() = Quiet(stringResource(R.string.quiet_scheduled), stringResource(R.string.quiet_scheduled_line), "clock")

@Composable
fun EmptySnoozed() = Quiet(stringResource(R.string.quiet_snoozed), stringResource(R.string.quiet_snoozed_line), "clock")

@Composable
private fun Quiet(headline: String, line: String?, etching: String?) {
    Column(Modifier.padding(top = 24.dp)) {
        Text(
            headline,
            Modifier.padding(horizontal = 24.dp).semantics { heading() },
            style = MaterialTheme.typography.titleLarge,
        )
        line?.let {
            Text(
                it,
                Modifier.padding(horizontal = 24.dp, vertical = 8.dp),
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        when (etching) {
            null -> Unit
            "birds" -> Etching(etching, Modifier.fillMaxWidth().padding(top = 96.dp))
            else -> Etching(etching, Modifier.align(Alignment.End).padding(top = 40.dp, end = 24.dp).widthIn(max = 220.dp).height(320.dp))
        }
    }
}
