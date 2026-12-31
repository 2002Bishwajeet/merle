package email.merle.android

import androidx.test.ext.junit.runners.AndroidJUnit4
import email.merle.android.data.MailRepository
import email.merle.android.data.Words
import email.merle.android.design.momentIn
import email.merle.android.list.Line
import email.merle.android.list.MailListViewModel
import email.merle.android.list.threads
import email.merle.android.session.SessionViewModel
import email.merle.core.Chosen
import email.merle.core.Folder
import email.merle.core.FolderRole
import email.merle.core.ListAction
import email.merle.core.Listed
import java.io.IOException
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeout
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

/** Putting a conversation off, in another folder, or in and out of Junk, and taking it back. */
@RunWith(AndroidJUnit4::class)
class FilingTest {
    @get:Rule val place = TestMail()

    private suspend fun MailRepository.holds(folder: ULong, thread: ULong) = read { it.conversations(folder, null) }.any { it.id == thread }

    private suspend fun MailRepository.folder(role: FolderRole): Folder = read { store -> store.folders().first { it.role == role } }

    /** Waits for the notice of what was done, and takes that back. */
    private suspend fun MailListViewModel.undone(said: Words) {
        val notice = checkNotNull(uiState.until { it.notice != null && !it.isActing }.notice)
        assertEquals(said, notice.words)
        heard(notice)
        undo(checkNotNull(notice.change))
    }

    private fun movedTo(folder: Int) = Words.Counted(R.plurals.moved_to, 1, Words.Own(folder))

    @Test
    fun aConversationMovesToAnotherFolderAndBack() = onMain {
        val mail = place.open(samples = 50u)
        val list = mail.list()
        val state = mail.readerOf("Invoice 218").run { uiState.until { it.conversation != null } to thread }
        val (reader, thread) = state
        val inbox = reader.folder!!
        assertTrue(reader.here!!.canMove)
        assertFalse(inbox.id in reader.elsewhere.folders.map(Folder::id))
        val archive = reader.elsewhere.folders.first { it.role == FolderRole.ARCHIVE }

        list.act(ListAction.Move(archive.id), inbox.id, thread)
        list.uiState.until { it.notice != null }
        assertTrue(mail.holds(archive.id, thread) && !mail.holds(inbox.id, thread))
        list.undone(movedTo(R.string.archive_folder))
        eventually { mail.holds(inbox.id, thread) && !mail.holds(archive.id, thread) }
    }

    @Test
    fun junkGoesToJunkAndWhatIsntComesOut() = onMain {
        val mail = place.open(samples = 50u)
        val list = mail.list()
        val (inbox, junk) = mail.folder(FolderRole.INBOX) to mail.folder(FolderRole.JUNK)
        val reader = mail.readerOf("Invoice 218")
        reader.uiState.until { it.conversation != null }.here!!.run { assertTrue(canJunk && !canUnjunk) }
        list.act(ListAction.Junk, inbox.id, reader.thread)
        list.uiState.until { it.notice != null }
        assertTrue(mail.holds(junk.id, reader.thread))
        list.undone(movedTo(R.string.junk))
        eventually { mail.holds(inbox.id, reader.thread) }

        val parcel = mail.readerOf("Your parcel is waiting for a fee", FolderRole.JUNK)
        parcel.uiState.until { it.conversation != null }.here!!.run { assertTrue(canUnjunk && !canJunk && !canSnooze) }
        list.act(ListAction.NotJunk, junk.id, parcel.thread)
        list.uiState.until { it.notice != null }
        assertTrue(mail.holds(inbox.id, parcel.thread))
        list.undone(movedTo(R.string.inbox))
        eventually { mail.holds(junk.id, parcel.thread) }
    }

    @Test
    fun mailMarkedAsJunkElsewhereStaysWhereItIs() = onMain {
        FakeMailServer("secret").use { server ->
            server.inbox += "Thursday"
            server.junk += 1
            val mail = place.open()
            mail.signedIn(server)
            val list = mail.readList()
            val thread = list.threads.single()
            assertEquals("Marked as not junk", list.after { act(ListAction.NotJunk, listOf(thread)) }.text)
            assertEquals(listOf(thread), list.threads)
        }
    }

    @Test
    fun aSnoozedConversationLeavesTheListAndUndoBringsItBack() = onMain {
        val mail = place.open(samples = 50u)
        val list = mail.list()
        val inbox = mail.inbox()
        val thread = mail.readerOf("Invoice 218").thread
        val later = Instant.now().plusSeconds(3600)
        list.act(ListAction.Snooze(later), inbox, thread)
        list.uiState.until { it.notice != null }
        assertFalse(mail.holds(inbox, thread))
        list.undone(Words.Counted(R.plurals.snoozed_until, 1, Words.Moment(later)))
        eventually { mail.holds(inbox, thread) }

        list.act(ListAction.Snooze(Instant.now().minusSeconds(1)), inbox, thread)
        val refused = list.uiState.until { it.notice != null }.notice
        assertEquals(Words.Said("Pick a time that hasn't passed yet."), refused?.words)
        assertTrue(mail.holds(inbox, thread))
    }

    @Test
    fun whatIsSnoozedComesBackWhileTheAppIsOpenAndWhenItIsBack() = onMain {
        val mail = place.open(samples = 50u)
        val session = SessionViewModel(mail)
        val list = mail.list()
        val inbox = mail.inbox()
        val thread = list.uiState.until { it.lines.isNotEmpty() }.lines.threads.first().thread
        fun isListed() = list.uiState.value.lines.contains(Line.Thread(Chosen(inbox, thread)))
        session.isOnScreen(true)
        // One that is due later doesn't keep it.
        val other = mail.read { store -> store.conversations(inbox, null).map(Listed::id).first { it != thread } }
        mail.snooze(inbox, other, Instant.now().plusSeconds(3600))
        mail.snooze(inbox, thread, Instant.now().plusSeconds(3))
        list.uiState.until { !isListed() }
        list.uiState.until { isListed() }

        // Nothing wakes it while the app is off the screen.
        session.isOnScreen(false)
        val until = Instant.now().plusSeconds(3)
        mail.snooze(inbox, thread, until)
        list.uiState.until { !isListed() }
        eventually { Instant.now() > until.plusSeconds(1) }
        assertFalse(mail.holds(inbox, thread))
        session.isOnScreen(true)
        list.uiState.until { isListed() }
        session.isOnScreen(false)
    }

    @Test
    fun aSecondSnoozeTakenBackLeavesTheFirst() = onMain {
        val mail = place.open(samples = 50u)
        val session = SessionViewModel(mail)
        val list = mail.list()
        val inbox = mail.inbox()
        val thread = list.uiState.until { it.lines.isNotEmpty() }.lines.threads.first().thread
        fun isListed() = list.uiState.value.lines.contains(Line.Thread(Chosen(inbox, thread)))
        session.isOnScreen(true)
        mail.snooze(inbox, thread, Instant.now().plusSeconds(5))
        val later = mail.snooze(inbox, thread, Instant.now().plusSeconds(3600))
        list.uiState.until { !isListed() }
        mail.undo(later)
        list.uiState.until { isListed() }
        session.isOnScreen(false)
    }

    @Test
    fun whatCannotBeWokenIsTriedAgain() = onMain {
        val mail = place.open(samples = 50u)
        val inbox = mail.inbox()
        val thread = mail.readerOf("Invoice 218").thread
        mail.snooze(inbox, thread, Instant.now().plusSeconds(1))
        var tries = 0
        val broken = MailRepository(place.directory, place.passwords, { if (tries++ == 0) throw IOException("The disk is full.") else KEY })
        val waking = launch { broken.wakeSnoozed() }
        assertEquals(Words.Said("The disk is full."), broken.nextTold())
        withTimeout(30_000) { while (!mail.holds(inbox, thread)) delay(100) }
        waking.cancel()
    }

    @Test
    fun aTimeOfTheUsersOwnIsThatOfThePhonesClock() {
        val day = LocalDate.of(2027, 1, 12)
        assertEquals(Instant.parse("2027-01-12T07:00:00Z"), momentIn(ZoneId.of("Europe/Paris"), day, 8, 0))
        assertEquals(Instant.parse("2027-01-12T02:30:00Z"), momentIn(ZoneId.of("Asia/Kolkata"), day, 8, 0))
    }
}
