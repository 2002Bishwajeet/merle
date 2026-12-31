package email.merle.android.design

import androidx.annotation.DrawableRes
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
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
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.dp
import email.merle.android.R

/**
 * A row of a page: its [title] with a [note] on it, between what is drawn at its [start] and at its [end]. Its [value]
 * goes below the title where large text leaves no room beside it. [modifier] says what a tap does.
 */
@Composable
fun PageRow(
    title: String,
    modifier: Modifier = Modifier,
    note: String? = null,
    value: String? = null,
    color: Color = MaterialTheme.colorScheme.onSurface,
    start: (@Composable () -> Unit)? = null,
    end: (@Composable () -> Unit)? = null,
) = Row(modifier.fillMaxWidth().heightIn(min = 56.dp).padding(horizontal = 24.dp, vertical = 8.dp), Arrangement.spacedBy(12.dp), Alignment.CenterVertically) {
    val muted = MaterialTheme.colorScheme.onSurfaceVariant
    if (start != null) Box(Modifier.widthIn(min = 40.dp), Alignment.Center) { start() }
    Column(Modifier.weight(1f)) {
        Text(title, style = MaterialTheme.typography.bodyLarge, color = color)
        if (note != null) Text(note, style = MaterialTheme.typography.bodyMedium, color = muted)
        if (value != null && isLargeText) Text(value, style = MaterialTheme.typography.bodyMedium, color = muted)
    }
    if (value != null && !isLargeText) Text(value, Modifier.widthIn(max = 160.dp), style = MaterialTheme.typography.bodyMedium, color = muted)
    end?.invoke()
}

/** The icon at the start of a row. */
fun rowIcon(@DrawableRes icon: Int): @Composable () -> Unit = { Mark(icon, MaterialTheme.colorScheme.onSurfaceVariant) }

/** What a tap on the row does, at its end: another page unless the [icon] says something else. */
fun rowMark(@DrawableRes icon: Int = R.drawable.ic_chevron_right): @Composable () -> Unit = { Mark(icon, MaterialTheme.colorScheme.onSurfaceVariant, size = 18.dp) }
