package email.merle.android.design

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
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.core.Person

/** Something in a field, with a way to take it out, and the [person] that it is about. */
@Composable
fun Chip(name: String, person: Person?, paper: Color = MaterialTheme.colorScheme.surfaceContainerHigh, isEditable: Boolean = true, remove: () -> Unit) = Surface(Modifier.padding(vertical = 4.dp), CircleShape, paper) {
    // The largest text needs the room for the name.
    val isLarge = isLargeText
    val pictured = person.takeIf { !isLarge }
    Row(Modifier.padding(start = if (pictured == null) 14.dp else 6.dp), Arrangement.spacedBy(8.dp), Alignment.CenterVertically) {
        pictured?.let { Avatar(it, 24.dp) }
        Text(name, Modifier.weight(1f, fill = false).padding(vertical = 4.dp), style = MaterialTheme.typography.bodyMedium, maxLines = if (isLarge) 3 else 1, overflow = TextOverflow.Ellipsis)
        IconButton(remove, Modifier.size(36.dp), isEditable, IconButtonDefaults.iconButtonColors(contentColor = MaterialTheme.colorScheme.onSurfaceVariant)) {
            Icon(painterResource(R.drawable.ic_close), stringResource(R.string.remove, name), Modifier.size(16.dp))
        }
    }
}
