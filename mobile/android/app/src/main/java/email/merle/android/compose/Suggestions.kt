package email.merle.android.compose

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.SegmentedListItem
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.android.design.Avatar
import email.merle.android.design.Mark
import email.merle.android.design.extendedColors
import email.merle.android.design.isLargeText
import email.merle.core.Person
import email.merle.core.Suggestion

/** Those who [typed] may be the start of. Return takes the first, unless [typed] [isWhole]. */
@Composable
fun Suggestions(suggestions: List<Suggestion>, typed: String, isWhole: Boolean, choose: (Person) -> Unit) = Column(
    Modifier.padding(vertical = 8.dp),
    Arrangement.spacedBy(ListItemDefaults.SegmentedGap),
) {
    suggestions.forEachIndexed { position, suggestion ->
        val key = @Composable {
            Row(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
                Mark(R.drawable.ic_lock, MaterialTheme.extendedColors.ok, size = 16.dp)
                Text(stringResource(R.string.has_key), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.extendedColors.ok)
            }
        }
        val isLarge = isLargeText
        SegmentedListItem(
            selected = position == 0 && !isWhole,
            onClick = { choose(suggestion.person) },
            shapes = ListItemDefaults.segmentedShapes(position, suggestions.size),
            modifier = Modifier.fillMaxWidth(),
            colors = ListItemDefaults.segmentedColors(selectedContainerColor = MaterialTheme.colorScheme.surfaceContainerHigh),
            leadingContent = if (isLarge) null else ({ Avatar(suggestion.person) }),
            supportingContent = {
                Column {
                    Text(marked(suggestion.person.email, typed), style = MaterialTheme.typography.bodyMedium)
                    if (isLarge && suggestion.hasKey) key()
                }
            },
            trailingContent = if (suggestion.hasKey && !isLarge) key else null,
        ) { Text(marked(suggestion.person.name, typed)) }
    }
}

private fun marked(text: String, typed: String) = buildAnnotatedString {
    append(text)
    val start = text.indexOf(typed, ignoreCase = true)
    if (start >= 0) addStyle(SpanStyle(fontWeight = FontWeight.SemiBold), start, start + typed.length)
}
