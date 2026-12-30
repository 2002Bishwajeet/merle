package email.merle.android.list

import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp

/** What the rows below it have in common, most often their day. */
@Composable
fun DayHeading(title: String) = Text(
    title,
    Modifier.padding(start = 24.dp, top = 16.dp, end = 24.dp, bottom = 8.dp).semantics { heading() },
    style = MaterialTheme.typography.labelLarge,
    color = MaterialTheme.colorScheme.onSurfaceVariant,
)
