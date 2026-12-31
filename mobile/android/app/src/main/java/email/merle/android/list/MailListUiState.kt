package email.merle.android.list

import androidx.compose.runtime.Immutable
import email.merle.android.data.Notice
import email.merle.core.Folder
import email.merle.core.InboxTab
import email.merle.core.Listed
import email.merle.core.MailAccount
import email.merle.core.ScheduledGroup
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

/** A mailbox as the list shows it: its lines from top to bottom, and the rows near the ones on screen. */
@Immutable
data class MailListUiState(
    val account: MailAccount? = null,
    val folders: List<Folder> = emptyList(),
    val tabs: List<InboxTab> = emptyList(),
    val folder: Folder? = null,
    val tab: InboxTab? = null,
    /** False until [lines] are this mailbox's own. */
    val isRead: Boolean = false,
    val lines: List<Line> = emptyList(),
    val rows: Map<ULong, ThreadSummary> = emptyMap(),
    /** In Drafts, those the server has no copy of. */
    val draftsHere: List<ThreadSummary> = emptyList(),
    val scheduled: List<ScheduledGroup> = emptyList(),
    /** Whether Scheduled is shown in place of [folder]. */
    val isScheduledOpen: Boolean = false,
    val notice: Notice? = null,
    val isChecking: Boolean = false,
) {
    val scheduledCount get() = scheduled.sumOf { it.messages.size }

    /** The conversations of the page around the line at [position]. */
    fun pageAt(position: Int): List<ULong> = threads(position / PAGE * PAGE, position / PAGE * PAGE + PAGE)

    /** With [found], and without the rows far from [position] once there are many. */
    fun with(found: List<ThreadSummary>, position: Int): MailListUiState {
        val all = rows + found.associateBy(ThreadSummary::id)
        if (all.size <= 2 * KEPT) return copy(rows = all)
        val near = threads(position - KEPT, position + KEPT).toSet()
        return copy(rows = all.filterKeys(near::contains))
    }

    private fun threads(from: Int, to: Int): List<ULong> =
        lines.subList(from.coerceIn(0, lines.size), to.coerceIn(0, lines.size)).mapNotNull { (it as? Line.Thread)?.id }
}

sealed interface Line {
    data class Day(val date: LocalDate) : Line

    data class Thread(val id: ULong) : Line
}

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
        add(Line.Thread(conversation.id))
    }
}
