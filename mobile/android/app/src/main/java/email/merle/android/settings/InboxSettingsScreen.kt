package email.merle.android.settings

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.HorizontalDivider
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import email.merle.android.R
import email.merle.android.design.CardPage
import email.merle.android.design.ChoiceRow
import email.merle.android.design.PageRow
import email.merle.android.design.rowMark
import email.merle.android.list.RowAction
import email.merle.android.list.Swipes

@Composable
fun InboxSettingsScreen(viewModel: InboxSettingsViewModel, openTabs: () -> Unit, close: () -> Unit) {
    val swipes by viewModel.swipes.collectAsStateWithLifecycle()
    InboxSettingsContent(swipes, viewModel::setSwipes, openTabs, close)
}

/** The Inbox's tabs, and what a swipe over a row does. */
@Composable
fun InboxSettingsContent(swipes: Swipes, setSwipes: (Swipes) -> Unit, openTabs: () -> Unit, close: () -> Unit) =
    CardPage(stringResource(R.string.inbox), stringResource(R.string.back_to, stringResource(R.string.settings)), close) {
        val name = @Composable { action: RowAction -> stringResource(if (action == RowAction.READ) R.string.read_or_unread else action.label) }
        PageRow(stringResource(R.string.inbox_tabs), Modifier.clickable(onClick = openTabs), end = rowMark())
        HorizontalDivider(Modifier.padding(horizontal = 24.dp))
        ChoiceRow(stringResource(R.string.swipe_right), RowAction.entries, swipes.leading, name) { setSwipes(swipes.copy(leading = it)) }
        HorizontalDivider(Modifier.padding(horizontal = 24.dp))
        ChoiceRow(stringResource(R.string.swipe_left), RowAction.entries, swipes.trailing, name) { setSwipes(swipes.copy(trailing = it)) }
    }
