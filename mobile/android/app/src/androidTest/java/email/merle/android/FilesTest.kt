package email.merle.android

import androidx.test.ext.junit.runners.AndroidJUnit4
import email.merle.android.data.MailRepository
import email.merle.android.data.Words
import email.merle.android.reader.FileId
import email.merle.android.reader.FileState
import email.merle.android.reader.ReaderUiState
import email.merle.android.reader.ReaderViewModel
import email.merle.android.session.SessionViewModel
import java.io.File
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.delay
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

/** The files of an email, on this phone or still on its server. */
@RunWith(AndroidJUnit4::class)
class FilesTest {
    @get:Rule val place = TestMail()

    /** Two chunks of an IMAP download. */
    private val content = ByteArray(1_200_000) { (it * 31 / 7).toByte() }

    private suspend fun MailRepository.reader(subject: String): Pair<ReaderViewModel, ReaderUiState> {
        val reader = readerOf(subject)
        return reader to reader.uiState.until { it.newest?.attachments?.isNotEmpty() == true && it.fetching.isEmpty() }
    }

    /** With an email whose file is still on its server. */
    private fun onServer(test: suspend CoroutineScope.(MailRepository, FakeMailServer) -> Unit) = onMain {
        FakeMailServer("secret").use { server ->
            server.inbox += "A file"
            server.letters[1] = ServedLetter.withFile("Notes.pdf", content)
            val mail = place.open()
            mail.signedIn(server)
            test(mail, server)
        }
    }

    @Test
    fun aFileIsLentUnderItsOwnNameAndGoesWhenTheUserIsBack() = onMain {
        val mail = place.open(samples = 50u)
        val session = SessionViewModel(mail)
        val (reader, state) = mail.reader("Invoice 218")
        val (message, file) = state.newest!!.let { it.id to it.attachments.single() }
        reader.files.open(message, file)
        val ready = reader.uiState.until { it.ready.isNotEmpty() }.ready.single()
        assertEquals("Invoice 218.pdf", ready.copy.name)
        assertEquals("%PDF", ready.copy.readText().take(4))
        assertEquals(listOf(ready.copy), place.copied)
        assertFalse(ready.isShared)

        // One that waits to be opened stays, however often the app is back.
        session.isOnScreen(true)
        mail.takeBackCopies()
        assertTrue(ready.copy.exists())
        session.isOnScreen(false)
        reader.files.handedOver(ready)
        assertTrue(reader.uiState.value.ready.isEmpty() && ready.copy.exists())
        session.isOnScreen(true)
        eventually { place.copied.isEmpty() }
        session.isOnScreen(false)

        // The app it is shared with may read it later.
        reader.files.share(message, file)
        val shared = reader.uiState.until { it.ready.isNotEmpty() }.ready.single()
        assertTrue(shared.isShared)
        reader.files.handedOver(shared)
        mail.takeBackCopies()
        assertEquals(listOf(shared.copy), place.copied)
        // Until the app starts anew.
        place.open().inbox()
        assertTrue(place.copied.isEmpty())
    }

    @Test
    fun aProgramIsNeverOpenedButCanBeShared() = onMain {
        val (reader, state) = place.open(samples = 50u).reader("Invoice 218")
        val program = state.newest!!.attachments.single().copy(opens = false)
        reader.files.open(state.newest!!.id, program)
        reader.files.share(state.newest!!.id, program)
        assertTrue(reader.uiState.until { it.ready.isNotEmpty() }.ready.single().isShared)
    }

    @Test
    fun aFileOnTheServerShowsHowFarItIsAndComesWhole() = onServer { mail, server ->
        val (reader, state) = mail.reader("A file")
        val (message, file) = state.newest!!.let { it.id to it.attachments.single() }
        assertFalse(file.here)
        val goesOn = server.filesStall()
        reader.files.open(message, file)
        val id = FileId(message, file.id)
        val written = (reader.uiState.until { (it.files[id] as? FileState.Getting)?.written?.let { written -> written > 0uL } == true }.files[id] as FileState.Getting).written
        assertTrue("$written", written < file.size)
        goesOn.countDown()
        val ready = reader.uiState.until { it.ready.isNotEmpty() }
        assertArrayEquals(content, ready.ready.single().copy.readBytes())
        assertEquals(null, ready.files[id])
        // It says that it is on this phone now.
        reader.uiState.until { it.newest?.attachments?.single()?.here == true }
    }

    @Test
    fun aDownloadThatIsStoppedOrLeftEndsAtOnceAndLeavesNothing() = onServer { mail, server ->
        val (reader, state) = mail.reader("A file")
        val (message, file) = state.newest!!.let { it.id to it.attachments.single() }
        val id = FileId(message, file.id)
        for (isLeft in listOf(false, true)) {
            val goesOn = server.filesStall()
            reader.files.open(message, file)
            reader.uiState.until { it.files[id] is FileState.Getting }
            if (isLeft) reader.leave() else reader.files.stop(id)
            // While the server still holds on to the chunk that is on its way.
            if (!isLeft) assertEquals(null, reader.uiState.value.files[id])
            goesOn.countDown()
            eventually { place.copied.isEmpty() && server.imapClients == 0 }
            assertTrue(reader.uiState.value.ready.isEmpty())
            if (!isLeft) assertEquals(null, reader.uiState.value.files[id])
        }
    }

    @Test
    fun aSecondTapOnAFileOnItsWayChangesNothing() = onServer { mail, server ->
        val (reader, state) = mail.reader("A file")
        val (message, file) = state.newest!!.let { it.id to it.attachments.single() }
        val folder = File(place.directory, "saved").apply(File::mkdirs)
        val goesOn = server.filesStall()
        reader.files.share(message, file)
        reader.uiState.until { (it.files[FileId(message, file.id)] as? FileState.Getting)?.written?.let { written -> written > 0uL } == true }
        reader.files.open(message, file)
        // Nor is an empty file left that looks saved.
        reader.files.save(message, file, OtherApp(folder).created("Mine.pdf"))
        eventually { folder.list()?.isEmpty() == true }
        assertEquals(1, server.imapClients)
        goesOn.countDown()
        val ready = reader.uiState.until { it.ready.isNotEmpty() && it.newest?.attachments?.single()?.here == true }.ready.single()
        assertTrue(ready.isShared)
        assertArrayEquals(content, ready.copy.readBytes())
        assertEquals(listOf(ready.copy), place.copied)
    }

    @Test
    fun aFailureAfterAStopIsNotShown() = onServer { mail, _ ->
        val (reader, state) = mail.reader("A file")
        val (message, file) = state.newest!!.let { it.id to it.attachments.single() }
        val folder = File(place.directory, "saved").apply(File::mkdirs)
        val app = OtherApp(folder)
        val goesOn = app.stalls()
        place.passwords.removeAll()
        reader.files.save(message, file, app.created("Mine.pdf"))
        eventually { app.isAskedToDelete }
        reader.files.stop(FileId(message, file.id))
        goesOn.countDown()
        eventually { folder.list()?.isEmpty() == true }
        delay(200)
        assertEquals(null, reader.uiState.value.files[FileId(message, file.id)])
    }

    @Test
    fun aReaderLeftAtAnyMomentLeavesNoCopy() = onMain {
        val mail = place.open(samples = 50u)
        for (moment in 0L..30L) {
            val (reader, state) = mail.reader("Invoice 218")
            reader.files.open(state.newest!!.id, state.newest!!.attachments.single())
            delay(moment)
            reader.leave()
        }
        // One that had just come waited to be opened.
        eventually {
            mail.takeBackCopies()
            place.copied.isEmpty()
        }
    }

    @Test
    fun aFileThatCannotBeGotSaysWhyAndCanBeTriedAgain() = onServer { mail, _ ->
        val (reader, state) = mail.reader("A file")
        val (message, file) = state.newest!!.let { it.id to it.attachments.single() }
        val account = mail.read { it.accounts().single().id }
        place.passwords.removeAll()
        reader.files.open(message, file)
        val id = FileId(message, file.id)
        val failed = reader.uiState.until { it.files[id] is FileState.Failed }.files[id] as FileState.Failed
        assertEquals(Words.Said("This phone no longer has the password of bea@example.org."), failed.reason)
        assertTrue(place.copied.isEmpty())
        place.passwords.save(account, "secret")
        reader.files.open(message, file)
        reader.uiState.until { it.ready.isNotEmpty() && it.files[id] == null }
    }

    @Test
    fun aFileIsSavedWhereTheUserPutsIt() = onServer { mail, _ ->
        val (reader, state) = mail.reader("A file")
        val (message, file) = state.newest!!.let { it.id to it.attachments.single() }
        val folder = File(place.directory, "saved").apply(File::mkdirs)
        val app = OtherApp(folder)
        reader.files.save(message, file, app.created("Mine.pdf"))
        assertEquals(Words.Own(R.string.saved, Words.Said("Notes.pdf")), mail.nextTold())
        assertArrayEquals(content, File(folder, "Mine.pdf").readBytes())
        eventually { place.copied.isEmpty() }
    }

    @Test
    fun theEmptyFileToSaveInGoesWhenTheFileCannotBeGot() = onServer { mail, _ ->
        val (reader, state) = mail.reader("A file")
        val (message, file) = state.newest!!.let { it.id to it.attachments.single() }
        val folder = File(place.directory, "saved").apply(File::mkdirs)
        val to = OtherApp(folder).created("Mine.pdf")
        place.passwords.removeAll()
        reader.files.save(message, file, to)
        reader.uiState.until { it.files[FileId(message, file.id)] is FileState.Failed }
        eventually { folder.list()?.isEmpty() == true }
    }
}
