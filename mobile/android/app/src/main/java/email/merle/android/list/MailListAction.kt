package email.merle.android.list

import email.merle.core.Chosen
import email.merle.core.Folder
import email.merle.core.InboxTab
import email.merle.core.ListAction
import java.time.Instant

/** What can be done on the list. */
sealed interface MailListAction {
    /** Shows the Inbox of [account], or without one that of every account. */
    data class ChooseAccount(val account: ULong?) : MailListAction

    data class ChooseFolder(val folder: Folder) : MailListAction

    data class ChooseTab(val tab: InboxTab) : MailListAction

    data class OpenPlace(val place: Place) : MailListAction

    /** The line at [position] is on screen and needs its row. */
    data class Show(val position: Int) : MailListAction

    /** Goes to another screen. */
    sealed interface Go : MailListAction

    data class Open(val chosen: Chosen) : Go

    data class OpenDraft(val draft: ULong) : Go

    data object Compose : Go

    /** Searches, from the mailbox shown. */
    data object Search : Go

    data object OpenTabs : Go

    data object AddAccount : Go

    data object OpenSettings : Go

    data class Select(val chosen: Chosen) : MailListAction

    /** Selects [chosen], or no longer. */
    data class Toggle(val chosen: Chosen) : MailListAction

    data object SelectAll : MailListAction

    data object StopSelecting : MailListAction

    data class Perform(val action: RowAction, val chosen: List<Chosen>) : MailListAction

    data class Act(val action: ListAction, val chosen: List<Chosen>) : MailListAction

    /** What to do with what was [Asked]; null for nothing. */
    data class Answer(val action: ListAction?) : MailListAction

    data class Unsnooze(val chosen: Chosen) : MailListAction

    data class SendNow(val draft: ULong) : MailListAction

    data class Reschedule(val draft: ULong, val at: Instant) : MailListAction

    data class DeleteScheduled(val draft: ULong) : MailListAction

    data object CheckNow : MailListAction

    data class SignInAgain(val account: ULong) : MailListAction
}
