package email.merle.android.reader

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.android.design.Avatar
import email.merle.android.design.color
import email.merle.android.design.isLargeText
import email.merle.android.design.shortDay
import email.merle.android.design.timeOf
import email.merle.core.OpenedMessage

/** Who an email is from, to whom, and when. */
@Composable
fun SenderLine(message: OpenedMessage) = Row(Modifier.semantics(mergeDescendants = true) {}, Arrangement.spacedBy(12.dp)) {
    val muted = MaterialTheme.colorScheme.onSurfaceVariant
    val isLarge = isLargeText
    val date = message.date?.let { stringResource(R.string.date_and_time, shortDay(it), timeOf(it)) }.orEmpty()
    val sentAt = @Composable { Text(date, style = MaterialTheme.typography.bodySmall, color = muted) }
    if (!isLarge) Avatar(message.sender)
    Column {
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
            Text(message.sender.name, Modifier.weight(1f), style = MaterialTheme.typography.bodyLarge, fontWeight = FontWeight.SemiBold)
            if (!isLarge) sentAt()
        }
        if (isLarge) sentAt()
        for (line in listOfNotNull(message.sender.email.takeIf { it != message.sender.name }, message.recipients)) {
            Text(line, style = MaterialTheme.typography.bodyMedium, color = muted)
        }
    }
}
