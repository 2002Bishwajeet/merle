package email.merle.android.compose

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.android.design.Avatar
import email.merle.android.design.Mark
import email.merle.android.design.extendedColors
import email.merle.android.design.isLargeText
import email.merle.core.Recipient
import email.merle.core.RecipientKey

/** Someone the message goes to, and whether it can be encrypted to them. */
@Composable
fun RecipientRow(recipient: Recipient) {
    val row = Modifier.fillMaxWidth().heightIn(min = 56.dp).padding(horizontal = 8.dp, vertical = 8.dp).semantics(mergeDescendants = true) {}
    if (isLargeText) {
        Column(row, Arrangement.spacedBy(4.dp)) {
            Text(recipient.person.name, style = MaterialTheme.typography.bodyLarge)
            KeyMark(recipient.key)
        }
    } else {
        Row(row, Arrangement.spacedBy(12.dp), Alignment.CenterVertically) {
            Avatar(recipient.person)
            Text(recipient.person.name, Modifier.weight(1f), style = MaterialTheme.typography.bodyLarge)
            KeyMark(recipient.key, Modifier.widthIn(max = 180.dp))
        }
    }
}

@Composable
private fun KeyMark(key: RecipientKey, modifier: Modifier = Modifier) = Row(modifier, Arrangement.spacedBy(6.dp), Alignment.CenterVertically) {
    val isReady = key is RecipientKey.Ready
    val color = if (isReady) MaterialTheme.extendedColors.ok else MaterialTheme.colorScheme.onSurfaceVariant
    Mark(if (isReady) R.drawable.ic_circle_check else R.drawable.ic_key_round, color, size = 16.dp)
    val words = when (key) {
        is RecipientKey.Ready -> stringResource(R.string.has_key)
        is RecipientKey.NotInUse -> stringResource(R.string.key_not_in_use)
        is RecipientKey.Unusable -> stringResource(R.string.the_key, key.why)
        is RecipientKey.Missing -> stringResource(R.string.no_key)
    }
    Text(words, style = MaterialTheme.typography.bodyMedium, color = color)
}
