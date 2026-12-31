package email.merle.android.search

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.android.data.shown
import email.merle.android.design.QuietButton
import email.merle.android.design.scaled

/** That the servers are being searched, or why they couldn't be; nothing once they were. */
@Composable
fun ServerNotice(found: Found, onAction: (SearchAction) -> Unit) = Column(
    Modifier.fillMaxWidth().semantics { liveRegion = LiveRegionMode.Polite },
) {
    val quiet = MaterialTheme.colorScheme.onSurfaceVariant
    val inset = Modifier.padding(horizontal = 24.dp, vertical = 20.dp)
    if (found.asking.isNotEmpty()) {
        Row(inset, Arrangement.spacedBy(12.dp), Alignment.CenterVertically) {
            CircularProgressIndicator(Modifier.size(20.dp.scaled).clearAndSetSemantics {}, strokeWidth = 2.dp)
            Text(stringResource(R.string.searching_server), style = MaterialTheme.typography.bodyMedium, color = quiet)
        }
    } else if (found.refusals.isNotEmpty()) {
        Column(inset) {
            if (found.added.isEmpty()) Text(stringResource(R.string.only_here), style = MaterialTheme.typography.bodyMedium, color = quiet)
            for (refusal in found.refusals.values.toSet()) Text(refusal.shown, style = MaterialTheme.typography.bodyMedium, color = quiet)
            QuietButton(stringResource(R.string.search_server), Modifier.padding(top = 12.dp), R.drawable.ic_globe) { onAction(SearchAction.AskAgain) }
        }
    }
}
