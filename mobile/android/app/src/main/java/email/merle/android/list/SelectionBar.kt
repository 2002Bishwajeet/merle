package email.merle.android.list

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.android.design.Mark
import email.merle.android.design.TimeMenu
import email.merle.android.design.isLargeText
import email.merle.core.ListAction

private val offered = listOf(RowAction.ARCHIVE, RowAction.DELETE, RowAction.MOVE, RowAction.SNOOZE, RowAction.READ)

/** What to do with the selected conversations, under the thumb. */
@Composable
fun SelectionBar(state: MailListUiState, onAction: (MailListAction) -> Unit) = Surface(color = MaterialTheme.colorScheme.surfaceContainerHigh) {
    val places = state.foldersOf(state.selected)
    Row(
        Modifier.fillMaxWidth().windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Horizontal + WindowInsetsSides.Bottom)).padding(horizontal = 4.dp, vertical = 4.dp),
    ) {
        var isSnoozing by rememberSaveable { mutableStateOf(false) }
        for (action in offered) {
            Box(Modifier.weight(1f)) {
                Choice(state, action, !state.isActing && state.can(action, places)) {
                    if (action == RowAction.SNOOZE) isSnoozing = true else onAction(MailListAction.Perform(action, state.selected.toList()))
                }
                if (action == RowAction.SNOOZE) {
                    TimeMenu(isSnoozing, stringResource(R.string.snooze_now), R.drawable.ic_alarm_clock, { isSnoozing = false }) { onAction(MailListAction.Act(ListAction.Snooze(it), state.selected.toList())) }
                }
            }
        }
    }
}

@Composable
private fun Choice(state: MailListUiState, action: RowAction, isEnabled: Boolean, perform: () -> Unit) {
    val isUnread = state.hasUnread(state.selected)
    val isStarred = state.areStarred(state.selected)
    val label = stringResource(action.labelFor(isUnread, isStarred))
    val short = when {
        action == RowAction.READ -> stringResource(if (isUnread) R.string.read else R.string.unread)
        else -> label
    }
    Column(
        Modifier.fillMaxWidth().clip(MaterialTheme.shapes.medium).clickable(isEnabled, role = Role.Button, onClick = perform)
            .semantics { contentDescription = label }.heightIn(min = 60.dp).alpha(if (isEnabled) 1f else 0.38f),
        Arrangement.spacedBy(4.dp, Alignment.CenterVertically),
        Alignment.CenterHorizontally,
    ) {
        Mark(action.iconFor(isUnread, isStarred), MaterialTheme.colorScheme.onSurface)
        // Five words side by side stay whole up to there.
        if (!isLargeText) Text(short, Modifier.clearAndSetSemantics {}, style = MaterialTheme.typography.labelMedium, maxLines = 1)
    }
}
