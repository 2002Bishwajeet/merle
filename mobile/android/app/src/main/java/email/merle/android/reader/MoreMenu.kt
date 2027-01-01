package email.merle.android.reader

import android.content.pm.PackageManager
import androidx.compose.runtime.Composable
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import email.merle.android.R
import email.merle.android.design.ItemsMenu
import email.merle.android.design.SheetItem
import email.merle.core.AnswerKind
import email.merle.core.Body
import email.merle.core.ListAction

/** What is done less often with a conversation. */
@Composable
fun MoreMenu(isOpen: Boolean, state: ReaderUiState, close: () -> Unit, snooze: () -> Unit, ask: (ReaderSheet) -> Unit, pick: (ReaderAction) -> Unit) {
    val (here, newest) = state.here to state.newest
    val canPrint = LocalContext.current.packageManager.hasSystemFeature(PackageManager.FEATURE_PRINTING)
    val answers = buildList {
        if ((newest?.correspondents ?: 0uL) > 1uL) add(SheetItem(R.drawable.ic_reply_all, stringResource(R.string.reply_all)) { pick(ReaderAction.Answer(AnswerKind.REPLY_ALL)) })
        add(SheetItem(R.drawable.ic_forward, stringResource(R.string.forward)) { pick(ReaderAction.Answer(AnswerKind.FORWARD)) })
    }
    val filing = buildList {
        if (here?.canSnooze == true) add(SheetItem(R.drawable.ic_alarm_clock, stringResource(R.string.snooze)) { snooze() })
        if (here?.canMove == true && !state.elsewhere.isNone) add(SheetItem(R.drawable.ic_folder_input, stringResource(R.string.move)) { ask(ReaderSheet.MOVE) })
        add(SheetItem(R.drawable.ic_mail, stringResource(R.string.mark_unread)) { pick(ReaderAction.MarkUnread) })
    }
    val rest = buildList {
        if (here?.unsubscribe != null) add(SheetItem(R.drawable.ic_mail_x, stringResource(R.string.unsubscribe)) { ask(ReaderSheet.UNSUBSCRIBE) })
        if (here?.canJunk == true) add(SheetItem(R.drawable.ic_octagon_alert, stringResource(R.string.junk)) { pick(ReaderAction.File(ListAction.Junk)) })
        if (here?.canUnjunk == true) add(SheetItem(R.drawable.ic_inbox, stringResource(R.string.not_junk)) { pick(ReaderAction.File(ListAction.NotJunk)) })
        if (newest != null && newest.body !is Body.NotDownloaded && canPrint) {
            add(SheetItem(R.drawable.ic_printer, stringResource(R.string.print_more)) { if (newest.decrypted) ask(ReaderSheet.PRINT) else pick(ReaderAction.Print(newest)) })
        }
    }
    ItemsMenu(isOpen, listOf(answers, filing, rest), close = close)
}
