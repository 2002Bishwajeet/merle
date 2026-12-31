package email.merle.android

import androidx.test.ext.junit.runners.AndroidJUnit4
import email.merle.android.data.MailRepository
import email.merle.android.list.KEPT
import email.merle.android.list.MailListViewModel
import email.merle.android.list.MoreAction
import email.merle.android.list.Place
import email.merle.android.list.RowAction
import email.merle.android.list.Swipes
import email.merle.android.list.areStarred
import email.merle.android.list.can
import email.merle.android.list.destinations
import email.merle.android.list.foldersOf
import email.merle.android.list.hasUnread
import email.merle.android.list.labelFor
import email.merle.android.list.more
import email.merle.android.list.setSwipes
import email.merle.android.list.swipes
import email.merle.core.Chosen
import email.merle.core.Folder
import email.merle.core.FolderRole
import email.merle.core.ListAction
import email.merle.core.Undoable
import java.time.Instant
import kotlinx.coroutines.CompletableDeferred
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

/** Doing something with many conversations at once. */
@RunWith(AndroidJUnit4::class)
class SelectingTest {
    @get:Rule val place = TestMail()

    private suspend fun samples(count: UInt = 50u) = place.open(count).readList()

    private suspend fun MailRepository.countIn(folder: ULong) = read { it.conversations(folder, null).size }

    private fun MailListViewModel.can(action: RowAction, chosen: List<Chosen>) = uiState.value.run { can(action, foldersOf(chosen)) }

    /** Shows the rows around the first line. */
    private suspend fun MailListViewModel.load() {
        show(0)
        uiState.until { it.rows.isNotEmpty() }
    }

    @Test
    fun holdingARowSelectsItAndATapAddsOrTakesAway() = onMain {
        val list = samples()
        val (first, second) = list.threads
        assertFalse(list.uiState.value.isSelecting)
        list.select(first)
        list.toggle(second)
        assertEquals(setOf(first, second), list.uiState.value.selected)
        list.toggle(first)
        assertEquals(setOf(second), list.uiState.value.selected)
        list.toggle(second)
        assertFalse("nothing is left to do something with", list.uiState.value.isSelecting)
    }

    @Test
    fun twoHundredRowsLeaveAtOnceAndComeBackWithOneUndo() = onMain {
        val list = samples(10_000u)
        val before = list.threads
        assertTrue(before.size > 9_000)
        for ((action, words) in listOf(
            ListAction.Archive to "200 archived",
            ListAction.Trash to "200 moved to Trash",
            ListAction.Junk to "200 moved to Junk",
            ListAction.File("promotions") to "200 moved to Promotions",
        )) {
            before.take(200).forEach(list::select)
            assertTrue("rows aren't needed for it", list.uiState.value.rows.isEmpty())
            val notice = list.after { act(action, uiState.value.selected.toList()) }
            assertEquals(words, notice.text)
            assertFalse("selecting ends once it is done", list.uiState.value.isSelecting)
            assertEquals(before.drop(200), list.threads)
            list.undo(checkNotNull(notice.change))
            list.uiState.until { list.threads == before }
        }
    }

    @Test
    fun twoHundredRowsAreMovedSnoozedMarkedAndStarred() = onMain {
        val mail = place.open(1_000u)
        val list = mail.readList()
        val before = list.threads
        val chosen = before.take(200)
        val archive = list.folder(FolderRole.ARCHIVE).id
        val archived = mail.countIn(archive)
        val moved = list.after { act(ListAction.Move(archive), chosen) }
        assertEquals("200 moved to Archive", moved.text)
        assertEquals(archived + 200, mail.countIn(archive))
        list.undo(checkNotNull(moved.change))
        list.uiState.until { list.threads == before }
        assertEquals(archived, mail.countIn(archive))

        val snoozed = list.after { act(ListAction.Snooze(Instant.now().plusSeconds(3_600)), chosen) }
        assertTrue(snoozed.text, snoozed.text.startsWith("200 snoozed until "))
        assertEquals(200uL, list.uiState.value.snoozedCount)
        list.undo(checkNotNull(snoozed.change))
        list.uiState.until { list.threads == before && it.snoozedCount == 0uL }

        suspend fun rows() = mail.read { it.threads(chosen.first().folder, chosen.map(Chosen::thread)) }
        val stars = rows().count { it.starred }
        for ((action, words) in listOf(ListAction.Read(false) to "200 marked as unread", ListAction.Read(true) to "200 marked as read")) {
            chosen.forEach(list::select)
            assertEquals(words, list.after { act(action, chosen) }.text)
            assertFalse(list.uiState.value.isSelecting)
            assertTrue(rows().all { it.unread != action.read })
        }
        val starred = list.after { act(ListAction.Star(true), chosen) }
        assertTrue(starred.text, starred.text.endsWith(" starred"))
        assertTrue(rows().all { it.starred })
        mail.undo(checkNotNull(starred.change))
        assertEquals(stars, rows().count { it.starred })
    }

    /** A store whose changes wait until [goesOn]. */
    private inner class Busy : MailRepository(place.directory, place.passwords, { KEY }, { it.addSampleMail(50u) }) {
        var goesOn = CompletableDeferred<Unit>()
        var acted = 0
        var undone = 0

        override suspend fun act(chosen: List<Chosen>, action: ListAction): Undoable {
            acted++
            goesOn.await()
            return super.act(chosen, action)
        }

        override suspend fun undo(change: Undoable) {
            undone++
            super.undo(change)
        }
    }

    @Test
    fun whatIsBeingDoneIsSaidAndNotDoneAgain() = onMain {
        val mail = Busy()
        val list = mail.readList()
        val before = list.threads
        val rows = before.take(3)
        rows.forEach(list::select)
        list.act(ListAction.Archive, rows)
        assertTrue(list.uiState.value.isActing)
        list.act(ListAction.Trash, rows)
        list.act(ListAction.Archive, rows.take(1))
        assertEquals(1, mail.acted)
        list.toggle(rows[0])
        assertEquals("what is being done keeps its rows", rows.toSet(), list.uiState.value.selected)

        val working = checkNotNull(list.uiState.until { it.notice != null }.notice)
        assertEquals("Archiving 3…", working.text)
        assertTrue(working.isWorking && working.change == null)

        // Of these, one is in neither.
        val first = mail.goesOn
        mail.goesOn = CompletableDeferred()
        list.act(ListAction.Archive, listOf(rows[1], before[3]))
        assertEquals(2, mail.acted)
        first.complete(Unit)
        list.uiState.until { it.acting == setOf(before[3]) }
        mail.goesOn.complete(Unit)
        list.uiState.until { !it.isActing }
        assertFalse(list.uiState.value.isSelecting)
        assertEquals(before.drop(4), list.threads)
        assertEquals("Archived", list.uiState.value.notice?.text)
    }

    @Test
    fun undoRunsOnce() = onMain {
        val mail = Busy().apply { goesOn.complete(Unit) }
        val list = mail.readList()
        val before = list.threads
        val change = checkNotNull(list.after { act(ListAction.Trash, before.take(3)) }.change)
        list.undo(change)
        list.undo(change)
        list.uiState.until { list.threads == before }
        list.undo(change)
        assertEquals(1, mail.undone)
    }

    @Test
    fun aPlaceIsChosenOnce() = onMain {
        val list = samples()
        val row = list.threads.first()
        for (action in listOf(RowAction.SNOOZE, RowAction.MOVE)) {
            list.perform(action, listOf(row))
            assertEquals(action to listOf(row), list.uiState.value.asked?.run { this.action to chosen })
            assertNull(list.uiState.value.notice)
        }
        val archive = ListAction.Move(list.folder(FolderRole.ARCHIVE).id)
        val notice = list.after {
            answer(archive)
            answer(archive)
        }
        assertEquals("Moved to Archive", notice.text)
        assertNotNull(notice.change)
        assertNull(list.uiState.value.asked)
        // Nothing is chosen after all.
        list.perform(RowAction.SNOOZE, listOf(list.threads.first()))
        list.answer(null)
        assertTrue(list.uiState.value.run { asked == null && !isActing })
    }

    @Test
    fun nothingSelectedOffersNothing() = onMain {
        val list = samples()
        assertTrue(RowAction.entries.none { list.can(it, emptyList()) } && list.uiState.value.more.isEmpty())
        list.act(ListAction.Archive, emptyList())
        assertTrue(list.uiState.value.run { notice == null && !isActing })
    }

    /** The server has to make a move before there is anything it could change. */
    @Test
    fun whatWaitsForTheServerIsNotCountedAndStaysSelected() = onMain {
        val list = samples()
        val (first, second) = list.threads
        list.after { act(ListAction.Archive, listOf(first)) }
        val archive = list.folder(FolderRole.ARCHIVE)
        list.shows(archive)
        val moving = Chosen(archive.id, first.thread)
        assertTrue(moving in list.threads)
        list.select(moving)
        val notice = list.after { act(ListAction.Trash, listOf(moving, second)) }
        assertEquals("Moved to Trash", notice.text)
        assertEquals(setOf(moving), list.uiState.value.selected)
        assertEquals("Still being moved on the server. Try again once that's done.", list.after { act(ListAction.Star(true), listOf(moving)) }.text)
        assertEquals(setOf(moving), list.uiState.value.selected)
    }

    @Test
    fun rowsThatAreNotLoadedAreMarkedEitherWay() = onMain {
        val list = samples(1_000u)
        list.load()
        list.select(list.uiState.value.rows.entries.first { !it.value.starred }.key)
        assertEquals(listOf(MoreAction.STAR, MoreAction.JUNK), list.uiState.value.more)
        list.selectAll()
        assertEquals(listOf(MoreAction.MARK_READ, MoreAction.MARK_UNREAD, MoreAction.STAR, MoreAction.REMOVE_STAR, MoreAction.JUNK), list.uiState.value.more)
    }

    @Test
    fun allOfAMailboxAreSelectedWithoutTheirRows() = onMain {
        val list = samples(10_000u)
        list.load()
        list.selectAll()
        assertEquals(list.threads.toSet(), list.uiState.value.selected)
        assertTrue(list.uiState.value.selected.size > 9_000)
        assertTrue(list.uiState.value.rows.size <= 2 * KEPT)
    }

    @Test
    fun leavingTheMailboxOrTheTabEndsSelecting() = onMain {
        val list = samples()
        val state = list.uiState.value
        val ways = listOf<MailListViewModel.() -> Unit>(
            { choose(state.tabs.last()) },
            { choose(folder(FolderRole.ARCHIVE)) },
            { open(Place.SNOOZED) },
            { openInbox(state.scope) },
        )
        for (leave in ways) {
            list.openInbox(state.scope, state.tabs.first().id)
            list.uiState.until { it.isRead }
            list.select(list.threads.first())
            assertTrue(list.uiState.value.isSelecting)
            list.leave()
            assertFalse(list.uiState.value.isSelecting)
        }
    }

    @Test
    fun whatLeftTheListIsNoLongerSelected() = onMain {
        val mail = place.open(50u)
        val list = mail.readList()
        val rows = list.threads.take(3)
        rows.forEach(list::select)
        // As when a sync finds it moved elsewhere.
        mail.act(listOf(rows[1]), ListAction.Archive)
        assertEquals(setOf(rows[0], rows[2]), list.uiState.until { it.selected.size < 3 }.selected)
    }

    @Test
    fun whatIsRefusedStaysSelected() = onMain {
        val list = samples()
        list.shows(list.folder(FolderRole.JUNK))
        val row = list.threads.first()
        list.select(row)
        assertNull(list.after { act(ListAction.Junk, listOf(row)) }.change)
        assertEquals(setOf(row), list.uiState.value.selected)
    }

    @Test
    fun onlyWhatTheMailboxAllowsIsOffered() = onMain {
        val list = samples()
        val inbox = list.threads.take(1)
        assertEquals(RowAction.entries - RowAction.NOTHING, RowAction.entries.filter { list.can(it, inbox) })
        list.select(inbox.single())
        assertTrue(MoreAction.JUNK in list.uiState.value.more && MoreAction.NOT_JUNK !in list.uiState.value.more)
        val places = list.uiState.value.run { destinations(foldersOf(inbox), folders, tabs) }
        assertEquals(list.uiState.value.tabs, places.tabs)
        assertTrue(places.folders.none { it.role == FolderRole.INBOX } && places.folders.any { it.role == FolderRole.ARCHIVE })

        suspend fun expect(role: FolderRole, expected: List<RowAction>, junk: Boolean, notJunk: Boolean) {
            list.shows(list.folder(role))
            val row = list.threads.first()
            assertEquals("$role", expected, RowAction.entries.filter { list.can(it, listOf(row)) })
            list.select(row)
            val more = list.uiState.value.more
            assertEquals("$role", junk to notJunk, (MoreAction.JUNK in more) to (MoreAction.NOT_JUNK in more))
            assertTrue(list.uiState.value.run { destinations(foldersOf(selected), folders, tabs) }.tabs.isEmpty())
        }
        expect(FolderRole.JUNK, listOf(RowAction.DELETE, RowAction.MOVE, RowAction.READ, RowAction.STAR), junk = false, notJunk = true)
        expect(FolderRole.DRAFTS, listOf(RowAction.DELETE, RowAction.READ, RowAction.STAR), junk = false, notJunk = false)
    }

    @Test
    fun whatAnActionIsCalledFollowsTheRows() = onMain {
        val list = samples()
        list.load()
        val rows = list.uiState.value.rows
        val unread = rows.entries.first { it.value.unread }.key
        val read = rows.entries.first { !it.value.unread && !it.value.starred }.key
        fun label(action: RowAction, vararg chosen: Chosen) = list.uiState.value.run { action.labelFor(hasUnread(chosen.toList()), areStarred(chosen.toList())) }
        assertEquals(R.string.mark_read, label(RowAction.READ, unread, read))
        assertEquals(R.string.mark_unread, label(RowAction.READ, read))
        assertEquals(R.string.star, label(RowAction.STAR, read))
        assertEquals("Starred", list.after { perform(RowAction.STAR, listOf(read)) }.text)
        assertEquals(R.string.remove_star, label(RowAction.STAR, read))
        assertEquals("Marked as unread", list.after { perform(RowAction.READ, listOf(read)) }.text)
        assertTrue(list.uiState.value.hasUnread(listOf(read)))
    }

    @Test
    fun aSwipeDoesWhatItDidUntilAnotherIsChosen() = onMain {
        val mail = place.open(50u)
        val list = mail.readList()
        assertEquals(Swipes(RowAction.NOTHING, RowAction.ARCHIVE), list.uiState.value.swipes)
        val chosen = Swipes(RowAction.STAR, RowAction.SNOOZE)
        mail.setSwipes(chosen)
        list.uiState.until { it.swipes == chosen }
        assertEquals("it is kept", chosen, place.open().swipes())
    }

    @Test
    fun aMailboxThatIsGoneAllowsNothing() = onMain {
        val list = samples()
        assertEquals(emptyList<Folder>(), list.uiState.value.foldersOf(listOf(Chosen(ULong.MAX_VALUE, 1uL))))
        assertFalse(list.can(RowAction.READ, listOf(Chosen(ULong.MAX_VALUE, 1uL))))
    }
}
