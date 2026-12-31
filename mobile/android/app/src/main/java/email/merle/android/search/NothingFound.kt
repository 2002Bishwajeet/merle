package email.merle.android.search

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.android.design.QuietButton
import email.merle.android.list.title
import email.merle.core.Folder

/** Neither the phone nor a server has it; what else can be tried, which is every folder where only [folder] was searched. */
@Composable
fun NothingFound(found: Found, folder: Folder?, onAction: (SearchAction) -> Unit) = Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(horizontal = 24.dp, vertical = 32.dp)) {
    val only = folder.takeIf { !found.isEverywhere }
    Text(
        stringResource(R.string.nothing_for, found.text.trim()),
        Modifier.semantics {
            heading()
            liveRegion = LiveRegionMode.Polite
        },
        style = MaterialTheme.typography.titleLarge,
    )
    Text(
        if (only == null) stringResource(R.string.try_other_words) else stringResource(R.string.only_folder, only.title),
        Modifier.padding(top = 8.dp, bottom = 16.dp),
        style = MaterialTheme.typography.bodyMedium,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
    )
    FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        if (only != null) QuietButton(stringResource(R.string.search_every_folder), icon = R.drawable.ic_folders) { onAction(SearchAction.Choose(isEverywhere = true)) }
        QuietButton(stringResource(R.string.clear)) { onAction(SearchAction.Clear) }
    }
}
