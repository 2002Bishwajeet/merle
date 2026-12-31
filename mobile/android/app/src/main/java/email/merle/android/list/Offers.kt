package email.merle.android.list

import androidx.compose.runtime.Immutable
import email.merle.android.R
import email.merle.core.Chosen
import email.merle.core.Folder
import email.merle.core.FolderRole
import email.merle.core.InboxTab
import email.merle.core.ListAction

// What can be done with conversations, by what the mailboxes they are in allow.

/** Where conversations can go: to the Inbox's tabs, and to folders. */
data class Destinations(val tabs: List<InboxTab> = emptyList(), val folders: List<Folder> = emptyList()) {
    val isNone get() = tabs.isEmpty() && folders.isEmpty()
}

/** Where mail of each of [from] can go: to the Inbox's [tabs] from an Inbox, and to the other [folders] of its account. */
fun destinations(from: List<Folder>, folders: List<Folder>, tabs: List<InboxTab>): Destinations {
    if (!from.all(Folder::canMove)) return Destinations()
    val account = from.map(Folder::account).distinct().singleOrNull()
    return Destinations(
        tabs = if (tabs.size > 1 && from.all { it.role == FolderRole.INBOX }) tabs else emptyList(),
        folders = folders.filter { it.account == account && it.id != from.singleOrNull()?.id },
    )
}

fun MailListUiState.foldersOf(chosen: Collection<Chosen>): List<Folder> {
    val ids = chosen.mapTo(mutableSetOf(), Chosen::folder)
    return folders.filter { it.id in ids }
}

/** Whether [action] can be done with mail of each of [places]. */
fun MailListUiState.can(action: RowAction, places: List<Folder>): Boolean = places.isNotEmpty() && when (action) {
    RowAction.ARCHIVE -> places.all(Folder::canArchive)
    RowAction.DELETE -> places.all(Folder::canTrash)
    RowAction.SNOOZE -> places.all(Folder::canSnooze)
    RowAction.MOVE -> !destinations(places, folders, tabs).isNone
    RowAction.READ, RowAction.STAR -> true
    RowAction.NOTHING -> false
}

/** What [actions] a mailbox allows with a row, and which of them a swipe does. */
@Immutable
data class Offered(val actions: List<RowAction> = emptyList(), val swipes: Swipes = Swipes())

/** By the id of each mailbox shown. */
val MailListUiState.offered: Map<ULong, Offered>
    get() = mailboxes.associate { folder -> folder.id to Offered(RowAction.entries.filter { can(it, listOf(folder)) }, swipes) }

/** Whether any is unread, as far as the rows near the screen tell. */
fun MailListUiState.hasUnread(chosen: Collection<Chosen>): Boolean = chosen.any { rows[it]?.unread ?: true }

fun MailListUiState.areStarred(chosen: Collection<Chosen>): Boolean = chosen.all { rows[it]?.starred == true }

/** What it is called for conversations of which one [isUnread], or that all are starred. */
fun RowAction.labelFor(isUnread: Boolean, isStarred: Boolean): Int = when {
    this == RowAction.READ && !isUnread -> R.string.mark_unread
    this == RowAction.STAR && isStarred -> R.string.remove_star
    else -> label
}

fun RowAction.iconFor(isUnread: Boolean, isStarred: Boolean): Int = when {
    this == RowAction.READ && !isUnread -> R.drawable.ic_mail
    this == RowAction.STAR && isStarred -> R.drawable.ic_star_fill
    else -> icon
}

/** What the menu over selected rows offers besides the bar below them. */
enum class MoreAction(val icon: Int, val label: Int, val action: ListAction) {
    MARK_READ(R.drawable.ic_mail_open, R.string.mark_read, ListAction.Read(true)),
    MARK_UNREAD(R.drawable.ic_mail, R.string.mark_unread, ListAction.Read(false)),
    STAR(R.drawable.ic_star, R.string.star, ListAction.Star(true)),
    REMOVE_STAR(R.drawable.ic_star_fill, R.string.remove_star, ListAction.Star(false)),
    JUNK(R.drawable.ic_octagon_alert, R.string.junk, ListAction.Junk),
    NOT_JUNK(R.drawable.ic_inbox, R.string.not_junk, ListAction.NotJunk),
}

/**
 * What More has for the selected rows. Only loaded rows tell what is unread or starred: with others among them it has both
 * ways to mark them.
 */
val MailListUiState.more: List<MoreAction>
    get() {
        val places = foldersOf(selected)
        if (places.isEmpty()) return emptyList()
        val marks = when {
            selected.any { it !in rows } -> listOf(MoreAction.MARK_READ, MoreAction.MARK_UNREAD, MoreAction.STAR, MoreAction.REMOVE_STAR)
            areStarred(selected) -> listOf(MoreAction.REMOVE_STAR)
            else -> listOf(MoreAction.STAR)
        }
        return marks + listOfNotNull(MoreAction.JUNK.takeIf { places.all(Folder::canJunk) }, MoreAction.NOT_JUNK.takeIf { places.all(Folder::canUnjunk) })
    }
