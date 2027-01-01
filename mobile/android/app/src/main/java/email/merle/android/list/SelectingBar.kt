package email.merle.android.list

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.android.design.BarButton
import email.merle.android.design.ItemsMenu
import email.merle.android.design.SheetItem
import email.merle.android.design.counted

/** Over the list while rows are selected: the way out, all of them, and what the bar below has no room for. */
@Composable
fun SelectingBar(state: MailListUiState, onAction: (MailListAction) -> Unit) = ListBar(start = 4.dp) {
    var isOpen by remember { mutableStateOf(false) }
    val isFree = !state.isActing
    BarButton(R.drawable.ic_close, R.string.stop_selecting, isFree) { onAction(MailListAction.StopSelecting) }
    Text(
        stringResource(R.string.selected_count, state.selected.size.counted),
        Modifier.weight(1f).padding(start = 4.dp).semantics {
            heading()
            liveRegion = LiveRegionMode.Polite
        },
        style = MaterialTheme.typography.titleLarge,
    )
    val all = stringResource(R.string.select_all)
    TextButton({ onAction(MailListAction.SelectAll) }, ButtonDefaults.shapes(), Modifier.semantics { contentDescription = all }, isFree) { Text(stringResource(R.string.all)) }
    Box {
        BarButton(R.drawable.ic_ellipsis, R.string.more, isFree) { isOpen = true }
        ItemsMenu(isOpen, listOf(state.more.map { more -> SheetItem(more.icon, stringResource(more.label)) { onAction(MailListAction.Act(more.action, state.selected.toList())) } })) { isOpen = false }
    }
}
