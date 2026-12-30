package email.merle.android.reader

import android.text.format.Formatter
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.android.design.Mark
import email.merle.android.design.color
import email.merle.core.AttachedFile

@Composable
fun AttachmentRow(file: AttachedFile) = Surface(
    Modifier.padding(top = 16.dp).fillMaxWidth().semantics(mergeDescendants = true) {},
    MaterialTheme.shapes.medium,
    MaterialTheme.colorScheme.surfaceContainerHigh,
) {
    Row(Modifier.padding(12.dp), Arrangement.spacedBy(12.dp), Alignment.CenterVertically) {
        Mark(R.drawable.ic_paperclip, MaterialTheme.colorScheme.onSurfaceVariant, size = 20.dp)
        Text(file.name, Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium)
        Text(
            Formatter.formatShortFileSize(LocalContext.current, file.size.toLong()),
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
}
