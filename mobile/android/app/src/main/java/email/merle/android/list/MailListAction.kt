package email.merle.android.list

import email.merle.core.Folder
import email.merle.core.InboxTab
import java.time.Instant

/** What can be done on the list. */
sealed interface MailListAction {
    data class ChooseFolder(val folder: Folder) : MailListAction

    data object OpenScheduled : MailListAction

    data class ChooseTab(val tab: InboxTab) : MailListAction

    /** The line at [position] is on screen and needs its row. */
    data class Show(val position: Int) : MailListAction

    /** Goes to another screen. */
    sealed interface Go : MailListAction

    data class Open(val thread: ULong, val folder: ULong) : Go

    data class OpenDraft(val draft: ULong) : Go

    data object Compose : Go

    /** Searches, from the mailbox shown. */
    data object Search : Go

    data class Archive(val thread: ULong, val folder: ULong) : MailListAction

    data class SendNow(val draft: ULong) : MailListAction

    data class Reschedule(val draft: ULong, val at: Instant) : MailListAction

    data class DeleteScheduled(val draft: ULong) : MailListAction

    data object CheckNow : MailListAction

    data object SignInAgain : MailListAction
}
