package email.merle.android

import androidx.lifecycle.SavedStateHandle
import androidx.test.ext.junit.runners.AndroidJUnit4
import email.merle.android.R
import email.merle.android.data.MailRepository
import email.merle.android.data.Words
import email.merle.android.list.KEPT
import email.merle.android.list.MailListUiState
import email.merle.android.list.MailListViewModel
import email.merle.android.list.PAGE
import email.merle.android.list.threads
import email.merle.android.reader.ReaderUiState
import email.merle.android.reader.ReaderViewModel
import email.merle.core.Body
import email.merle.core.Chosen
import email.merle.core.Folder
import email.merle.core.FolderRole
import email.merle.core.KeyDecision
import email.merle.core.KeyState
import email.merle.core.ListAction
import email.merle.core.Listed
import email.merle.core.OpenedMessage
import email.merle.core.RemoteImages
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

/** The list and the reader over it, on sample mail. */
@RunWith(AndroidJUnit4::class)
class MailTest {
    @get:Rule val place = TestMail()
    private val mail: MailRepository by lazy { place.open(samples = 200u) }

    private suspend fun list(saved: SavedStateHandle = SavedStateHandle()) =
        mail.list(saved).also { list -> list.uiState.until { it.lines.isNotEmpty() } }

    private fun MailListUiState.folder(role: FolderRole): Folder = folders.first { it.role == role }

    private operator fun MailListUiState.contains(thread: ULong) = lines.threads.any { it.thread == thread }

    private suspend fun MailListViewModel.from(name: String): ULong {
        show(0)
        return uiState.until { state -> state.rows.values.any { it.person.name.startsWith(name) } }.rows.values.first { it.person.name.startsWith(name) }.id
    }

    private suspend fun MailListViewModel.choose(role: FolderRole): MailListUiState {
        choose(uiState.value.folder(role))
        return uiState.until { it.folder?.role == role && it.lines.isNotEmpty() }
    }

    private suspend fun reader(folder: ULong, thread: ULong): Pair<ReaderViewModel, ReaderUiState> {
        val reader = ReaderViewModel(mail, folder, thread)
        val state = reader.uiState.until { (it.conversation != null && it.fetching.isEmpty()) || it.failure != null }
        if (state.newest?.body != Body.NotDownloaded) assertEquals(null, state.failure)
        return reader to state
    }

    @Test
    fun imagesOfAnEmailWaitUntilTheyAreAskedFor() = onMain {
        val (inbox, thread) = mail.readerOf("Two proofs of the winter poster").run { folder to thread }
        val (reader, state) = reader(inbox, thread)
        assertEquals(RemoteImages.BLOCKED, state.newest?.images)
        reader.loadImages(state.newest!!)
        reader.uiState.until { it.newest?.images == RemoteImages.LOADED }
        val (again, blocked) = reader(inbox, thread)
        assertEquals(RemoteImages.BLOCKED, blocked.newest?.images)
        again.alwaysLoadImages(blocked.newest!!)
        again.uiState.until { it.newest?.images != RemoteImages.BLOCKED }
        assertEquals(RemoteImages.LOADED, reader(inbox, thread).second.newest?.images)
    }

    @Test
    fun anEncryptedEmailOpensCheckedAndIsThenRead() = onMain {
        val list = list()
        val before = list.uiState.value.folder!!.unread
        val (_, state) = reader(list.uiState.value.folder!!.id, list.from("Inès"))
        val message = state.newest!!
        assertTrue((message.body as Body.Text).paragraphs.any { "Madame Roy" in it })
        assertEquals(KeyState.CHECKED, message.protection?.key?.state)
        list.uiState.until { it.folder?.unread == before - 1u }
    }

    @Test
    fun anEmailWithoutItsTextStaysUnread() = onMain {
        val list = list()
        val jonas = list.from("Jonas")
        val inbox = list.uiState.value.folder!!.id
        val before = mail.read { it.conversation(inbox, jonas) }.messages.last()
        mail.change { it.markRead(before.folder, before.id, false) }
        val (reader, state) = reader(inbox, jonas)
        assertEquals(Body.NotDownloaded, state.newest?.body)
        reader.fetchAgain(before.id)
        // The sample mail came without a password.
        assertEquals(Words.Said("This phone no longer has the password of bea@example.org."), reader.uiState.until { it.failure != null && it.fetching.isEmpty() }.failure)
        assertTrue(mail.read { it.conversation(inbox, jonas) }.messages.last().unread)
    }

    @Test
    fun aConversationShowsBeforeWhatStaysFoldedIsOpened() = onMain {
        val opens = CompletableDeferred<Unit>()
        var folded: ULong? = null
        val slow = object : MailRepository(place.directory, place.passwords, { KEY }, { it.addSampleMail(200u) }) {
            override suspend fun openMessage(id: ULong, loadImages: Boolean): OpenedMessage {
                if (id == folded) opens.await()
                return super.openMessage(id, loadImages)
            }
        }
        // The conversation in Sent opens with what came since.
        val sent = slow.read { store -> store.folders().first { it.role == FolderRole.SENT }.id }
        val thread = slow.read { store -> store.conversations(sent, null).map(Listed::id).first { store.conversation(sent, it).messages.last().folder != sent } }
        folded = slow.read { it.conversation(sent, thread) }.messages.last { it.folder == sent }.id
        val reader = ReaderViewModel(slow, sent, thread)
        assertEquals(null, reader.uiState.until { it.conversation != null }.here)
        opens.complete(Unit)
        assertEquals(folded, reader.uiState.until { it.here != null }.here?.id)
    }

    @Test
    fun aTextThatArrivesAfterTheReaderWasLeftIsNotRead() = onMain {
        val (asked, arrives) = CompletableDeferred<Unit>() to CompletableDeferred<Unit>()
        // Its text comes with the download, which ends when the test says so.
        val slow = object : MailRepository(place.directory, place.passwords, { KEY }, { it.addSampleMail(200u) }) {
            override suspend fun openMessage(id: ULong, loadImages: Boolean) =
                super.openMessage(id, loadImages).let { if (arrives.isCompleted) it else it.copy(body = Body.NotDownloaded) }

            override suspend fun download(message: ULong, account: ULong) {
                asked.complete(Unit)
                withContext(NonCancellable) { arrives.await() }
            }
        }
        val inbox = slow.inbox()
        val ines = slow.read { store ->
            store.threads(inbox, store.conversations(inbox, null).take(PAGE).map(Listed::id)).first { it.person.name.startsWith("Inès") }.id
        }
        suspend fun isUnread() = slow.read { it.conversation(inbox, ines) }.messages.last().unread
        assertTrue(isUnread())

        val reader = ReaderViewModel(slow, inbox, ines)
        asked.await()
        assertTrue(reader.uiState.value.fetching.isNotEmpty())
        reader.leave()
        arrives.complete(Unit)
        reader.uiState.until { it.fetching.isEmpty() }
        delay(500)
        assertTrue(isUnread())

        // One that stays open is read once its text is here.
        ReaderViewModel(slow, inbox, ines).uiState.until { it.newest?.body is Body.Text }
        eventually { !isUnread() }
    }

    @Test
    fun everyRowHeldIsStillThereAfterARefresh() = onMain {
        val mail = place.open(samples = 1_000u)
        val list = mail.list()
        list.uiState.until { it.lines.size > 500 }
        var held = 0
        for (position in 0..500 step PAGE) {
            list.show(position)
            val rows = list.uiState.until { state -> state.pageAt(position).all { it in state.rows } }.rows
            held = maxOf(held, rows.size)
            // What a refresh brings shows on a row that changed.
            val (changed, row) = rows.entries.first()
            mail.change { it.setStarred(changed.folder, changed.thread, !row.starred) }
            val again = list.uiState.until { it.rows[changed]?.starred != row.starred }
            assertEquals(rows.keys, again.rows.keys)
        }
        assertTrue("$held", held in 151..2 * KEPT)
    }

    @Test
    fun anArchivedConversationComesBackWithUndo() = onMain {
        val list = list()
        val marek = list.from("Marek")
        list.act(ListAction.Archive, list.uiState.value.folder!!.id, marek)
        val archived = list.uiState.until { marek !in it && it.notice != null }
        assertEquals(Words.Counted(R.plurals.archived, 1), archived.notice?.words)
        list.heard(archived.notice!!)
        list.undo(archived.notice.change!!)
        list.uiState.until { marek in it }
    }

    @Test
    fun whatIsDoneInAReaderIsDoneInItsOwnFolder() = onMain {
        val list = list()
        val marek = list.from("Marek")
        val (reader, _) = reader(list.uiState.value.folder!!.id, marek)
        assertFalse(marek in list.choose(FolderRole.SENT))
        list.act(ListAction.Trash, reader.folder, reader.thread)
        assertEquals(Words.Counted(R.plurals.moved_to, 1, Words.Own(R.string.trash)), list.uiState.until { it.notice != null }.notice?.words)
        assertTrue(marek in list.choose(FolderRole.TRASH))
    }

    @Test
    fun theMailboxIsStillChosenWhenAndroidEndedTheApp() = onMain {
        val saved = SavedStateHandle()
        val sent = list(saved).choose(FolderRole.SENT)
        val again = list(saved).uiState.value
        assertEquals(FolderRole.SENT, again.folder?.role)
        assertEquals(sent.lines, again.lines)
    }

    @Test
    fun aFailedReadLeavesTheListAndSaysWhy() = onMain {
        val list = list()
        val lines = list.uiState.value.lines
        mail.read { it.close() }
        // It fails, and has the list read again.
        assertTrue(runCatching { mail.change { it.folders() } }.isFailure)
        val state = list.uiState.until { it.notice != null }
        assertTrue(state.notice?.words is Words.Said)
        assertEquals(lines, state.lines)
    }

    @Test
    fun markingUnreadLeavesTheConversationUnreadInItsFolder() = onMain {
        val list = list()
        val nora = list.from("Nora")
        val folder = list.uiState.value.folder!!.id
        val (_, state) = reader(folder, nora)
        list.uiState.until { it.rows[Chosen(folder, nora)]?.unread == false }
        state.newestHere!!.let { list.markUnread(it.folder, it.id) }
        list.uiState.until { it.rows[Chosen(folder, nora)]?.unread == true }
    }

    @Test
    fun earlierEmailsAreFoldedUntilAskedFor() = onMain {
        val list = list()
        val (reader, state) = reader(list.uiState.value.folder!!.id, list.from("Nora"))
        assertEquals(6, state.conversation?.messages?.size)
        assertEquals(4, state.parts.size)
        assertEquals(ReaderUiState.Part.More(3), state.parts[1])
        reader.showAll()
        assertEquals(6, reader.uiState.value.parts.size)
    }

    @Test
    fun aKeyThatChangedIsNotCheckedAndTheReaderSaysWhy() = onMain {
        val list = list()
        val (reader, state) = reader(list.uiState.value.folder!!.id, list.from("Carol"))
        val key = state.newest!!.protection!!.key!!
        reader.decide(key.copy(fingerprint = key.fingerprint.reversed()), KeyDecision.CHECKED)
        assertEquals(Words.Said("They sent a different key since. Compare the new one."), reader.uiState.until { it.failure != null }.failure)
        reader.decide(key, KeyDecision.CHECKED)
        assertNotNull(reader.uiState.until { it.newest?.protection?.key?.state == KeyState.CHECKED })
    }
}
