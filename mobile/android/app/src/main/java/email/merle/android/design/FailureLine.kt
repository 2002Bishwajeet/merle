package email.merle.android.design

import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import email.merle.android.data.Words
import email.merle.android.data.shown

/** What went wrong, read out as it appears. */
@Composable
fun FailureLine(words: Words, modifier: Modifier = Modifier) = Text(
    words.shown,
    modifier.semantics { liveRegion = LiveRegionMode.Polite },
    style = MaterialTheme.typography.bodyMedium,
    color = MaterialTheme.colorScheme.error,
)
