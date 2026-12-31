package email.merle.android.list

import androidx.annotation.PluralsRes
import email.merle.android.R
import email.merle.android.data.Words
import email.merle.android.design.counted
import email.merle.core.Chosen
import email.merle.core.Folder
import email.merle.core.ListAction

// What is said of something done with conversations.

/** "Archiving 9,998…" */
fun MailListUiState.working(count: Int, action: ListAction): Words {
    val number = Words.Said(count.counted)
    return when (action) {
        ListAction.Archive -> Words.Own(R.string.archiving, number)
        is ListAction.Snooze -> Words.Own(R.string.snoozing, number)
        ListAction.NotJunk, is ListAction.Read, is ListAction.Star -> Words.Own(R.string.marking, number)
        ListAction.Trash, ListAction.Junk, is ListAction.Move, is ListAction.File -> Words.Own(R.string.moving_to, number, place(action))
    }
}

/** "Archived" for one conversation, "200 archived" for more. */
fun MailListUiState.done(action: ListAction, chosen: List<Chosen>): Words {
    fun said(@PluralsRes id: Int, vararg about: Words) = Words.Counted(id, chosen.size, *about)
    return when (action) {
        ListAction.Archive -> said(R.plurals.archived)
        // Where it can't come out of Junk, it was marked as junk elsewhere and stays there.
        ListAction.NotJunk -> if (foldersOf(chosen).all(Folder::canUnjunk)) said(R.plurals.moved_to, Words.Own(R.string.inbox)) else said(R.plurals.marked_not_junk)
        is ListAction.Snooze -> said(R.plurals.snoozed_until, Words.Moment(action.until))
        is ListAction.Read -> said(if (action.read) R.plurals.marked_read else R.plurals.marked_unread)
        is ListAction.Star -> said(if (action.starred) R.plurals.starred else R.plurals.star_removed)
        ListAction.Trash, ListAction.Junk, is ListAction.Move, is ListAction.File -> said(R.plurals.moved_to, place(action))
    }
}

/** Where [action] moves mail to. */
private fun MailListUiState.place(action: ListAction): Words = when (action) {
    ListAction.Junk -> Words.Own(R.string.junk)
    is ListAction.Move -> nameOf(action.to)
    is ListAction.File -> Words.Said(tabs.firstOrNull { it.id == action.tab }?.name.orEmpty())
    else -> Words.Own(R.string.trash)
}

/** What the folder with this [id] is called. */
fun MailListUiState.nameOf(id: ULong): Words = folders.firstOrNull { it.id == id }?.words ?: Words.Own(R.string.inbox)
