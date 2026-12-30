package email.merle.android.reader

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.android.design.Avatar
import email.merle.android.design.Mark
import email.merle.android.design.color
import email.merle.android.design.isLargeText
import email.merle.android.design.scaled
import email.merle.android.design.shortDay
import email.merle.core.MessageSummary

/** An email of a conversation that isn't open. */
@Composable
fun FoldedMessage(message: MessageSummary, open: () -> Unit) = Row(
    Modifier.fillMaxWidth().clickable(onClickLabel = stringResource(R.string.open_message), role = Role.Button, onClick = open)
        .heightIn(min = 64.dp).padding(horizontal = 16.dp, vertical = 8.dp),
    Arrangement.spacedBy(12.dp),
    Alignment.CenterVertically,
) {
    val isLarge = isLargeText
    val day = @Composable {
        Text(message.date?.let { shortDay(it) }.orEmpty(), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
    if (!isLarge) Avatar(message.sender)
    Column {
        Row(Modifier.fillMaxWidth(), Arrangement.spacedBy(8.dp), Alignment.CenterVertically) {
            Text(
                message.sender.name,
                Modifier.weight(1f),
                style = MaterialTheme.typography.bodyMedium,
                fontWeight = FontWeight.Medium,
                maxLines = if (isLarge) 2 else 1,
                overflow = TextOverflow.Ellipsis,
            )
            if (!isLarge) day()
        }
        if (isLarge) day()
        Text(
            if (message.encrypted) stringResource(R.string.encrypted_message) else message.snippet,
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

/** Stands for the [count] emails between the first folded one and the last. */
@Composable
fun MoreMessages(count: Int, show: () -> Unit) = Row(
    Modifier.fillMaxWidth().clickable(role = Role.Button, onClick = show).heightIn(min = 48.dp).padding(horizontal = 16.dp),
    Arrangement.spacedBy(12.dp),
    Alignment.CenterVertically,
) {
    Box(Modifier.width(40.dp.scaled), Alignment.Center) { Mark(R.drawable.ic_ellipsis, MaterialTheme.colorScheme.onSurfaceVariant, size = 20.dp) }
    Text(pluralStringResource(R.plurals.more_messages, count, count), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
}
