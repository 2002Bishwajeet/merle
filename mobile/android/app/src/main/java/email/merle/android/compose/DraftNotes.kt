package email.merle.android.compose

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.android.design.Mark
import email.merle.core.DraftNote

/** What to know about the message before it is sent, such as a missing key. */
@Composable
fun DraftNotes(notes: List<DraftNote>) {
    for (note in notes) {
        val color = if (note.stops) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant
        Row(Modifier.padding(top = 12.dp), Arrangement.spacedBy(8.dp)) {
            Mark(if (note.stops) R.drawable.ic_triangle_alert else R.drawable.ic_lock, color, Modifier.padding(top = 2.dp), 16.dp)
            Text(note.words, style = MaterialTheme.typography.bodyMedium, color = color)
        }
    }
}
