package email.merle.android.list

import androidx.annotation.StringRes
import email.merle.core.Folder
import email.merle.core.InboxTab

/** What can be done on the list. */
sealed interface MailListAction {
    data class ChooseFolder(val folder: Folder) : MailListAction

    data class ChooseTab(val tab: InboxTab) : MailListAction

    /** The line at [position] is on screen and needs its row. */
    data class Show(val position: Int) : MailListAction

    data class Open(val thread: ULong, val folder: ULong) : MailListAction

    data class Archive(val thread: ULong, val folder: ULong) : MailListAction

    data object CheckNow : MailListAction

    data object SignInAgain : MailListAction

    data class NotBuilt(@StringRes val feature: Int) : MailListAction
}
