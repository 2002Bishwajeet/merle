package email.merle.android.reader

import android.content.pm.PackageManager
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.android.design.BottomSheet
import email.merle.android.design.SheetItem
import email.merle.android.design.SheetItems
import email.merle.android.design.TimeSheet
import email.merle.android.list.icon
import email.merle.android.list.title
import email.merle.core.AnswerKind
import email.merle.core.Body

/** What the reader asks over the conversation. */
enum class ReaderSheet { MORE, SNOOZE, MOVE, UNSUBSCRIBE, PRINT }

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
        ReaderSheet.MORE -> MoreSheet(state, show, pick)
        ReaderSheet.SNOOZE -> TimeSheet(stringResource(R.string.snooze_until), stringResource(R.string.snooze_now), R.drawable.ic_alarm_clock, { show(null) }) { pick(ReaderAction.Snooze(it)) }
        ReaderSheet.MOVE -> BottomSheet(stringResource(R.string.move_to), { show(null) }) {
            SheetItems(state.elsewhere.map { folder -> SheetItem(folder.icon, folder.title) { pick(ReaderAction.Move(folder)) } })
        }
        ReaderSheet.UNSUBSCRIBE -> here?.unsubscribe?.let { offer ->
            Question(stringResource(R.string.unsubscribe_from, here.sender.name), offer.question, offer.button, { show(null) }) { pick(ReaderAction.Unsubscribe(here)) }
        }
        ReaderSheet.PRINT -> newest?.let {
            Question(stringResource(R.string.print_title, it.subject ?: stringResource(R.string.no_subject)), stringResource(R.string.print_encrypted), stringResource(R.string.print), { show(null) }) { pick(ReaderAction.Print(it)) }
        }
    }
}

/** What is done less often with a conversation. */
@Composable
private fun MoreSheet(state: ReaderUiState, show: (ReaderSheet?) -> Unit, pick: (ReaderAction) -> Unit) = BottomSheet(stringResource(R.string.more), { show(null) }) {
    val (here, newest) = state.here to state.newest
    val canPrint = LocalContext.current.packageManager.hasSystemFeature(PackageManager.FEATURE_PRINTING)
    val answers = buildList {
        if ((newest?.correspondents ?: 0uL) > 1uL) add(SheetItem(R.drawable.ic_reply_all, stringResource(R.string.reply_all)) { pick(ReaderAction.Answer(AnswerKind.REPLY_ALL)) })
        add(SheetItem(R.drawable.ic_forward, stringResource(R.string.forward)) { pick(ReaderAction.Answer(AnswerKind.FORWARD)) })
    }
    val filing = buildList {
        if (here?.canSnooze == true) add(SheetItem(R.drawable.ic_alarm_clock, stringResource(R.string.snooze)) { show(ReaderSheet.SNOOZE) })
        if (here?.canMove == true && state.elsewhere.isNotEmpty()) add(SheetItem(R.drawable.ic_folder_input, stringResource(R.string.move)) { show(ReaderSheet.MOVE) })
        add(SheetItem(R.drawable.ic_mail, stringResource(R.string.mark_unread)) { pick(ReaderAction.MarkUnread) })
    }
    val rest = buildList {
        if (here?.unsubscribe != null) add(SheetItem(R.drawable.ic_mail_x, stringResource(R.string.unsubscribe)) { show(ReaderSheet.UNSUBSCRIBE) })
        if (here?.canJunk == true) add(SheetItem(R.drawable.ic_octagon_alert, stringResource(R.string.junk)) { pick(ReaderAction.Junk) })
        if (here?.canUnjunk == true) add(SheetItem(R.drawable.ic_inbox, stringResource(R.string.not_junk)) { pick(ReaderAction.NotJunk) })
        if (newest != null && newest.body !is Body.NotDownloaded && canPrint) {
            add(SheetItem(R.drawable.ic_printer, stringResource(R.string.print_more)) { if (newest.decrypted) show(ReaderSheet.PRINT) else pick(ReaderAction.Print(newest)) })
        }
    }
    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
        for (group in listOf(answers, filing, rest)) if (group.isNotEmpty()) SheetItems(group)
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
