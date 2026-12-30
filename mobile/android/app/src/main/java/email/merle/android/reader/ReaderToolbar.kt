package email.merle.android.reader

import androidx.annotation.DrawableRes
import androidx.annotation.StringRes
import androidx.compose.foundation.layout.Box
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.FloatingToolbarDefaults
import androidx.compose.material3.HorizontalFloatingToolbar
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.IconButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.DpOffset
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.core.AnswerKind

/** What to do with a conversation, floating over it: filing it, and answering it as the main thing. */
@Composable
fun ReaderToolbar(state: ReaderUiState, onAction: (ReaderAction) -> Unit, modifier: Modifier = Modifier) {
    val folder = state.folder ?: return
    val fab = MaterialTheme.colorScheme.primary
    HorizontalFloatingToolbar(
        expanded = true,
        floatingActionButton = {
            FloatingToolbarDefaults.VibrantFloatingActionButton({ onAction(ReaderAction.Answer(AnswerKind.REPLY)) }, containerColor = fab, contentColor = MaterialTheme.colorScheme.onPrimary) {
                Icon(painterResource(R.drawable.ic_reply), stringResource(R.string.reply))
            }
        },
        modifier = modifier,
        colors = FloatingToolbarDefaults.vibrantFloatingToolbarColors(),
    ) {
        if (folder.canArchive) ToolbarButton(R.drawable.ic_archive, R.string.archive) { onAction(ReaderAction.Archive) }
        if (folder.canTrash) ToolbarButton(R.drawable.ic_trash, R.string.delete) { onAction(ReaderAction.Trash) }
        Box {
            var isOpen by remember { mutableStateOf(false) }
            val pick = { action: ReaderAction ->
                isOpen = false
                onAction(action)
            }
            ToolbarButton(R.drawable.ic_ellipsis, R.string.more) { isOpen = true }
            DropdownMenu(isOpen, { isOpen = false }, offset = DpOffset(0.dp, (-16).dp), containerColor = MaterialTheme.colorScheme.surfaceContainerHigh) {
                if ((state.newest?.correspondents ?: 0uL) > 1uL) {
                    DropdownMenuItem({ Text(stringResource(R.string.reply_all)) }, { pick(ReaderAction.Answer(AnswerKind.REPLY_ALL)) })
                }
                DropdownMenuItem({ Text(stringResource(R.string.forward)) }, { pick(ReaderAction.Answer(AnswerKind.FORWARD)) })
                DropdownMenuItem({ Text(stringResource(R.string.mark_unread)) }, { pick(ReaderAction.MarkUnread) })
            }
        }
    }
}

@Composable
private fun ToolbarButton(@DrawableRes icon: Int, @StringRes label: Int, onClick: () -> Unit) =
    IconButton(onClick, IconButtonDefaults.shapes()) { Icon(painterResource(icon), stringResource(label)) }
