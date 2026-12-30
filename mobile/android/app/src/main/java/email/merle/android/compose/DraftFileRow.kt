package email.merle.android.compose

import android.text.format.Formatter
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.IconButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.android.design.Mark
import email.merle.core.DraftFile

/** A file that goes with the message. */
@Composable
fun DraftFileRow(file: DraftFile, remove: () -> Unit) = Surface(
    Modifier.padding(top = 12.dp).fillMaxWidth(),
    MaterialTheme.shapes.medium,
    MaterialTheme.colorScheme.surfaceContainerHigh,
) {
    Row(Modifier.padding(start = 14.dp, top = 8.dp, end = 4.dp, bottom = 8.dp), Arrangement.spacedBy(12.dp), Alignment.CenterVertically) {
        Mark(R.drawable.ic_file_text, MaterialTheme.colorScheme.onSurfaceVariant)
        Column(Modifier.weight(1f).semantics(mergeDescendants = true) {}) {
            Text(file.name, style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.Medium, maxLines = 2, overflow = TextOverflow.MiddleEllipsis)
            val size = Formatter.formatShortFileSize(LocalContext.current, file.size.toLong())
            val kind = file.name.substringAfterLast('.', "").uppercase()
            Text(if (kind.isEmpty()) size else "$kind, $size", style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        IconButton(remove, IconButtonDefaults.shapes()) {
            Icon(painterResource(R.drawable.ic_close), stringResource(R.string.remove, file.name), tint = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
}
