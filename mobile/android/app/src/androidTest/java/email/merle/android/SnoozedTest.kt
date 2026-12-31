package email.merle.android

import androidx.test.ext.junit.runners.AndroidJUnit4
import email.merle.android.list.MailListViewModel
import email.merle.android.list.Place
import email.merle.android.list.RowAction
import email.merle.android.list.chosen
import email.merle.android.session.SessionViewModel
import email.merle.core.Chosen
import email.merle.core.ListAction
import java.time.Duration
import java.time.Instant
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

/** What waits for its time. */
@RunWith(AndroidJUnit4::class)
class SnoozedTest {
    @get:Rule val place = TestMail()

    private val MailListViewModel.waiting: List<Chosen> get() = uiState.value.snoozed.map { it.chosen }

    private fun days(count: Long) = Instant.now().plus(Duration.ofDays(count))

    /** The first two rows, of which the first comes back later, in the list of what is snoozed. */
    private suspend fun snoozed(list: MailListViewModel): Pair<Chosen, Chosen> {
        val (later, sooner) = list.threads
        list.after { act(ListAction.Snooze(days(3)), listOf(later)) }
        list.after { act(ListAction.Snooze(days(2)), listOf(sooner)) }
        assertTrue("they are only read while they show", list.uiState.value.snoozed.isEmpty() && list.uiState.value.snoozedCount == 2uL)
        list.open(Place.SNOOZED)
        list.uiState.until { it.snoozed.isNotEmpty() }
        return later to sooner
    }

    @Test
    fun whatIsSnoozedIsListedBySoonestDue() = onMain {
        val list = place.open(50u).readList()
        val (later, sooner) = snoozed(list)
        assertEquals(listOf(sooner, later), list.waiting)
        assertFalse(list.uiState.value.isInbox)
        list.openInbox(list.uiState.value.scope)
        list.uiState.until { it.isRead }
        assertTrue(list.uiState.value.snoozed.isEmpty() && later !in list.threads)
    }

    @Test
    fun oneComesBackNowAndUndoSnoozesItAgain() = onMain {
        val list = place.open(50u).readList()
        val (later, sooner) = snoozed(list)
        val notice = list.after { unsnooze(later) }
        assertEquals("Back in Inbox", notice.text)
        assertEquals(listOf(sooner), list.waiting)
        assertTrue(later in list.threads)
        list.undo(checkNotNull(notice.change))
        list.uiState.until { list.waiting == listOf(sooner, later) && later !in list.threads }
    }

    @Test
    fun anotherTimePutsItInItsNewPlace() = onMain {
        val list = place.open(50u).readList()
        val (later, sooner) = snoozed(list)
        val soon = Instant.now().plusSeconds(3_600)
        list.after {
            perform(RowAction.SNOOZE, listOf(later))
            answer(ListAction.Snooze(soon))
        }
        assertEquals(listOf(later, sooner), list.waiting)
        assertTrue(Duration.between(soon, list.uiState.value.snoozed.first().until).abs() < Duration.ofSeconds(1))
    }

    /** Nothing else has it read again once the earlier time comes. */
    @Test
    fun anEarlierTimeIsWaitedFor() = onMain {
        val mail = place.open(50u)
        val session = SessionViewModel(mail)
        session.isOnScreen(true)
        val list = mail.readList()
        val (later, sooner) = snoozed(list)
        list.act(ListAction.Snooze(Instant.now().plusSeconds(3)), listOf(later))
        list.uiState.until { list.waiting == listOf(sooner) }
        assertTrue(later in list.threads)
        session.isOnScreen(false)
    }
}
