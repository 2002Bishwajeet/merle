package email.merle.android.compose

import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.android.data.Words
import email.merle.android.design.FailureLine
import email.merle.android.design.QuietButton

/** Looks online for the key [given] lacks. Nobody is asked before it is tapped. */
@Composable
fun KeySearch(given: String, domain: String, isSearching: Boolean, unfound: Words?, find: () -> Unit) {
    QuietButton(
        stringResource(R.string.look_for_key, given),
        Modifier.fillMaxWidth(),
        R.drawable.ic_search,
        if (isSearching) stringResource(R.string.looking_for_key, given) else null,
        find,
    )
    if (unfound != null) FailureLine(unfound, Modifier.padding(start = 8.dp, top = 8.dp, end = 8.dp))
    Text(
        stringResource(R.string.asks_servers, domain),
        Modifier.padding(horizontal = 8.dp, vertical = 8.dp),
        style = MaterialTheme.typography.bodySmall,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
    )
}
