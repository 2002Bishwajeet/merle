package email.merle.android.compose

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.android.design.Mark
import email.merle.core.Person

/** Who an answer goes to, on one line that opens into the fields. */
@Composable
fun ShortRecipients(people: Map<Recipients, List<Person>>, open: () -> Unit) = Row(
    Modifier.fillMaxWidth().clickable(onClickLabel = stringResource(R.string.show_recipients), role = Role.Button, onClick = open).heightIn(min = 52.dp),
    Arrangement.spacedBy(12.dp),
    Alignment.CenterVertically,
) {
    Text(stringResource(R.string.to), color = MaterialTheme.colorScheme.onSurfaceVariant)
    Text(Recipients.entries.flatMap { people[it].orEmpty() }.joinToString { it.name }, Modifier.weight(1f), maxLines = 1, overflow = TextOverflow.Ellipsis)
    Mark(R.drawable.ic_chevron_down, MaterialTheme.colorScheme.onSurfaceVariant, size = 20.dp)
}
