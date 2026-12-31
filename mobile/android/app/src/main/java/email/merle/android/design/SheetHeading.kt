package email.merle.android.design

import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp

/** What the things below it in a sheet have in common. */
@Composable
fun SheetHeading(title: String, modifier: Modifier = Modifier) = Text(
    title,
    modifier.padding(start = 8.dp, end = 8.dp, bottom = 8.dp).semantics { heading() },
    style = MaterialTheme.typography.labelLarge,
    color = MaterialTheme.colorScheme.onSurfaceVariant,
)
