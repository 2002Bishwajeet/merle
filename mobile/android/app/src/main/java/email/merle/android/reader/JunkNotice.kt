package email.merle.android.reader

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.android.design.Mark

/** Says that an email is taken for junk, and lets the user say it isn't. */
@Composable
fun JunkNotice(notJunk: () -> Unit) = Surface(
    Modifier.padding(top = 12.dp).fillMaxWidth(),
    MaterialTheme.shapes.medium,
    MaterialTheme.colorScheme.surfaceContainerHigh,
    MaterialTheme.colorScheme.onSurface,
) {
    FlowRow(Modifier.heightIn(min = 48.dp).padding(start = 16.dp, end = 4.dp), Arrangement.SpaceBetween, itemVerticalAlignment = Alignment.CenterVertically) {
        Row(Modifier.padding(vertical = 12.dp), Arrangement.spacedBy(12.dp), Alignment.CenterVertically) {
            Mark(R.drawable.ic_octagon_alert, MaterialTheme.colorScheme.onSurfaceVariant, size = 18.dp)
            Text(stringResource(R.string.looks_like_junk), style = MaterialTheme.typography.bodyMedium)
        }
        TextButton(notJunk, ButtonDefaults.shapes()) { Text(stringResource(R.string.not_junk)) }
    }
}
