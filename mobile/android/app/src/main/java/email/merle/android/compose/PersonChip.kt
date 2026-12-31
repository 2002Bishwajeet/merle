package email.merle.android.compose

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.IconButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.android.design.Avatar
import email.merle.android.design.isLargeText
import email.merle.core.Person

/** Someone the message goes to, with a way to take them out. */
@Composable
fun PersonChip(person: Person, isEditable: Boolean, remove: () -> Unit) = Surface(Modifier.padding(vertical = 4.dp), CircleShape, MaterialTheme.colorScheme.surfaceContainerHigh) {
    // The largest text needs the room for the name.
    val isLarge = isLargeText
    Row(Modifier.padding(start = if (isLarge) 14.dp else 6.dp), Arrangement.spacedBy(8.dp), Alignment.CenterVertically) {
        if (!isLarge) Avatar(person, 24.dp)
        Text(person.name, Modifier.weight(1f, fill = false).padding(vertical = 4.dp), style = MaterialTheme.typography.bodyMedium, maxLines = if (isLarge) 3 else 1, overflow = TextOverflow.Ellipsis)
        IconButton(remove, Modifier.size(36.dp), isEditable, IconButtonDefaults.iconButtonColors(contentColor = MaterialTheme.colorScheme.onSurfaceVariant)) {
            Icon(painterResource(R.drawable.ic_close), stringResource(R.string.remove, person.name), Modifier.size(16.dp))
        }
    }
}
