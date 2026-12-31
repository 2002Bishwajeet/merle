package email.merle.android.reader

import androidx.compose.material3.FloatingToolbarDefaults
import androidx.compose.material3.HorizontalFloatingToolbar
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import email.merle.android.R
import email.merle.android.design.BarButton
import email.merle.core.AnswerKind
import email.merle.core.ListAction

/** What to do with a conversation, floating over it: filing it, and answering it as the main thing. */
@Composable
fun ReaderToolbar(state: ReaderUiState, onAction: (ReaderAction) -> Unit, modifier: Modifier = Modifier) {
    val folder = state.folder ?: return
    var sheet by rememberSaveable { mutableStateOf<ReaderSheet?>(null) }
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
        if (folder.canArchive) BarButton(R.drawable.ic_archive, R.string.archive) { onAction(ReaderAction.File(ListAction.Archive)) }
        if (folder.canTrash) BarButton(R.drawable.ic_trash, R.string.delete) { onAction(ReaderAction.File(ListAction.Trash)) }
        BarButton(R.drawable.ic_ellipsis, R.string.more) { sheet = ReaderSheet.MORE }
    }
    ReaderSheets(sheet, state, { sheet = it }, onAction)
}
