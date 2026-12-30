package email.merle.android.search

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.IconButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.android.design.Mark

/** The last searches, to run one again or to remove it. */
@Composable
fun RecentSearches(recent: List<String>, onAction: (SearchAction) -> Unit) {
    if (recent.isEmpty()) return
    val focus = LocalFocusManager.current
    val quiet = MaterialTheme.colorScheme.onSurfaceVariant
    Column(Modifier.verticalScroll(rememberScrollState())) {
        Row(Modifier.padding(start = 24.dp, end = 8.dp), verticalAlignment = Alignment.CenterVertically) {
            Text(stringResource(R.string.recent), Modifier.weight(1f).semantics { heading() }, style = MaterialTheme.typography.labelLarge, color = quiet)
            val spoken = stringResource(R.string.clear_recent)
            TextButton({ onAction(SearchAction.ForgetAll) }, ButtonDefaults.shapes(), Modifier.semantics { contentDescription = spoken }) {
                Text(stringResource(R.string.clear_all))
            }
        }
        for (search in recent) {
            Row(
                Modifier.fillMaxWidth().clickable(onClickLabel = stringResource(R.string.search), role = Role.Button) {
                    onAction(SearchAction.Repeat(search))
                    focus.clearFocus()
                }.heightIn(min = 48.dp).padding(start = 24.dp, end = 8.dp),
                Arrangement.spacedBy(20.dp),
                Alignment.CenterVertically,
            ) {
                Mark(R.drawable.ic_clock, quiet, size = 20.dp)
                Text(search, Modifier.weight(1f).padding(vertical = 4.dp), style = MaterialTheme.typography.bodyLarge)
                IconButton({ onAction(SearchAction.Forget(search)) }, IconButtonDefaults.shapes()) {
                    Icon(painterResource(R.drawable.ic_close), stringResource(R.string.remove, search), Modifier, quiet)
                }
            }
        }
    }
}
