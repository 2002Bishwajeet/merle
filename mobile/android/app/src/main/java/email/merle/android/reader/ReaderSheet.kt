package email.merle.android.reader

import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import email.merle.android.R
import email.merle.android.list.MoveSheet

/** What the reader asks over the conversation. */
enum class ReaderSheet { MOVE, UNSUBSCRIBE, PRINT }

/** The [sheet] that is open. [show] goes to another, or closes it. */
@Composable
fun ReaderSheets(sheet: ReaderSheet?, state: ReaderUiState, show: (ReaderSheet?) -> Unit, onAction: (ReaderAction) -> Unit) {
    val pick = { action: ReaderAction ->
        show(null)
        onAction(action)
    }
    val (here, newest) = state.here to state.newest
    when (sheet) {
        null -> Unit
        ReaderSheet.MOVE -> MoveSheet(state.elsewhere, state.tab, { show(null) }) { pick(ReaderAction.File(it)) }
        ReaderSheet.UNSUBSCRIBE -> here?.unsubscribe?.let { offer ->
            Question(stringResource(R.string.unsubscribe_from, here.sender.name), offer.question, offer.button, { show(null) }) { pick(ReaderAction.Unsubscribe(here)) }
        }
        ReaderSheet.PRINT -> newest?.let {
            Question(stringResource(R.string.print_title, it.subject ?: stringResource(R.string.no_subject)), stringResource(R.string.print_encrypted), stringResource(R.string.print), { show(null) }) { pick(ReaderAction.Print(it)) }
        }
    }
}

/** Asks before something is done. The title may hold a name as long as its sender likes, and leaves room for what is [text]. */
@Composable
private fun Question(title: String, text: String, button: String, close: () -> Unit, agree: () -> Unit) = AlertDialog(
    onDismissRequest = close,
    title = { Text(title, maxLines = 3, overflow = TextOverflow.Ellipsis) },
    text = { Text(text, Modifier.verticalScroll(rememberScrollState())) },
    confirmButton = { TextButton(agree) { Text(button) } },
    dismissButton = { TextButton(close) { Text(stringResource(R.string.cancel)) } },
)
