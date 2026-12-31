package email.merle.android.list

import androidx.compose.runtime.Immutable
import email.merle.android.data.Notice
import email.merle.core.Chosen
import email.merle.core.Folder
import email.merle.core.FolderRole
import email.merle.core.InboxTab
import email.merle.core.Listed
import email.merle.core.MailAccount
import email.merle.core.ScheduledGroup
import email.merle.core.SnoozedThread
import email.merle.core.ThreadSummary
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId

/**
 * How many rows are asked for at once, and how far from the row on screen they are kept: 200 at most, which is also the
 * most a store answers at once.
 */
const val PAGE = 50
const val KEPT = 100

/** Mail, or what waits for its time in its place. */
enum class Place { MAIL, SNOOZED, SCHEDULED }

/** A mailbox as the list shows it: its lines from top to bottom, and the rows near the ones on screen. */
@Immutable
data class MailListUiState(
    val accounts: List<MailAccount> = emptyList(),
    /** The account whose mail is shown; null for all of them. */
    val scope: ULong? = null,
    /** Those of every account. None are there before the first sync. */
    val folders: List<Folder> = emptyList(),
    val tabs: List<InboxTab> = emptyList(),
    /** Null for the Inbox of every account. */
    val folder: Folder? = null,
    val tab: InboxTab? = null,
    val place: Place = Place.MAIL,
    /** False until [lines] are this mailbox's own. */
    val isRead: Boolean = false,
    val lines: List<Line> = emptyList(),
    val rows: Map<Chosen, ThreadSummary> = emptyMap(),
    /** The rows chosen to do something with, near the screen or not. */
    val selected: Set<Chosen> = emptySet(),
    /** The conversations something is being done with, until the list shows it. */
    val acting: Set<Chosen> = emptySet(),
    /** What a time or a place is being chosen for. */
    val asked: Asked? = null,
    val swipes: Swipes = Swipes(),
    /** In Drafts, those the server has no copy of. */
    val draftsHere: List<ThreadSummary> = emptyList(),
    /** Read only while they are shown. */
    val snoozed: List<SnoozedThread> = emptyList(),
    val scheduled: List<ScheduledGroup> = emptyList(),
    val notice: Notice? = null,
    val isChecking: Boolean = false,
) {
    val snoozedCount: ULong get() = folders.filter { scope == null || it.account == scope }.sumOf(Folder::snoozed)
    val scheduledCount: Int get() = scheduled.sumOf { it.messages.size }
    val isSelecting: Boolean get() = selected.isNotEmpty()
    val isActing: Boolean get() = acting.isNotEmpty()

    /** Whether the mail of every account is shown together. */
    val showsAll: Boolean get() = scope == null && (place != Place.MAIL || folder == null)

    /** The account a new message is from: the one shown, or the first of all. */
    val account: MailAccount? get() = (folder?.account ?: scope).let { id -> accounts.firstOrNull { it.id == id } } ?: accounts.firstOrNull()

    /** The accounts whose mail is shown. */
    val shown: List<MailAccount>
        get() {
            val one = folder?.account?.takeIf { place == Place.MAIL } ?: scope
            return accounts.filter { one == null || it.id == one }
        }

    /** False until the first sync has made the mailboxes. */
    val hasMailboxes: Boolean get() = folder != null || (scope == null && folders.isNotEmpty())

    /** The mailbox shown, or the Inbox of every account. */
    val mailboxes: List<Folder> get() = folder?.let(::listOf) ?: inboxes(scope)

    val isInbox: Boolean get() = place == Place.MAIL && (folder == null || folder.role == FolderRole.INBOX)

    /** The Inboxes of [account], or without one of every account. */
    fun inboxes(account: ULong?): List<Folder> = folders.filter { it.role == FolderRole.INBOX && (account == null || it.account == account) }

    /** The conversations of the page around the line at [position]. */
    fun pageAt(position: Int): List<Chosen> = threads(position / PAGE * PAGE, position / PAGE * PAGE + PAGE)

    /** With [found], and without the rows far from [position] once there are many. */
    fun with(found: Map<Chosen, ThreadSummary>, position: Int): MailListUiState {
        val all = rows + found
        if (all.size <= 2 * KEPT) return copy(rows = all)
        val near = threads(position - KEPT, position + KEPT).toSet()
        return copy(rows = all.filterKeys(near::contains))
    }

    private fun threads(from: Int, to: Int): List<Chosen> = lines.subList(from.coerceIn(0, lines.size), to.coerceIn(0, lines.size)).threads
}

sealed interface Line {
    data class Day(val date: LocalDate) : Line

    data class Thread(val chosen: Chosen) : Line
}

val List<Line>.threads: List<Chosen> get() = mapNotNull { (it as? Line.Thread)?.chosen }

/** [listed], newest first, with a heading above the first conversation of each day. */
fun linesOf(listed: List<Listed>, zone: ZoneId): List<Line> = buildList(listed.size + listed.size / 8) {
    var day: LocalDate? = null
    var start = Instant.MAX
    var end = Instant.MIN
    for (conversation in listed) {
        val date = conversation.date
        if (date != null && (date < start || date >= end)) {
            val its = date.atZone(zone).toLocalDate()
            start = its.atStartOfDay(zone).toInstant()
            end = its.plusDays(1).atStartOfDay(zone).toInstant()
            if (its != day) add(Line.Day(its))
            day = its
        }
        add(Line.Thread(Chosen(conversation.folder, conversation.id)))
    }
}
