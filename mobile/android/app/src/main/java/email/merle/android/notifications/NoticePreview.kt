package email.merle.android.notifications

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Image
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.core.NotifyShows

/** A made-up notification with what the chosen setting would have it say. */
@Composable
fun NoticePreview(shows: NotifyShows, modifier: Modifier = Modifier) {
    val title = stringResource(if (shows == NotifyShows.ONLY_THAT_MAIL_CAME) R.string.new_mail else R.string.notice_sample_sender)
    val line = if (shows == NotifyShows.SENDER_AND_SUBJECT) stringResource(R.string.notice_sample_subject) else null
    val spoken = stringResource(R.string.notice_says, listOfNotNull(title, line).joinToString(", "))
    Box(modifier.fillMaxWidth().clip(MaterialTheme.shapes.medium).clearAndSetSemantics { contentDescription = spoken }) {
        Image(painterResource(R.drawable.art_welcome), null, Modifier.matchParentSize(), Alignment.BottomCenter, ContentScale.Crop)
        val colors = MaterialTheme.colorScheme
        Surface(Modifier.padding(start = 12.dp, top = 48.dp, end = 12.dp, bottom = 16.dp).fillMaxWidth(), MaterialTheme.shapes.large, border = BorderStroke(1.dp, colors.outlineVariant)) {
            Column(Modifier.padding(12.dp)) {
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                    Text(title, Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.SemiBold)
                    Text(stringResource(R.string.notice_now), style = MaterialTheme.typography.bodySmall, color = colors.onSurfaceVariant)
                }
                if (line != null) Text(line, style = MaterialTheme.typography.bodyMedium)
            }
        }
    }
}
