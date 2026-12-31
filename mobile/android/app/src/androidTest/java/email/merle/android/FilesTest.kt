package email.merle.android

import androidx.test.ext.junit.runners.AndroidJUnit4
import email.merle.android.data.MailRepository
import email.merle.android.data.SavedFile
import email.merle.android.data.Words
import email.merle.android.reader.FileId
import email.merle.android.reader.FileState
import email.merle.android.reader.ReaderViewModel
import email.merle.android.session.SessionViewModel
import email.merle.core.AttachedFile
import java.io.File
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

    /** Four chunks of an IMAP download. */
    private val content = ByteArray(2_400_000) { (it * 31 / 7).toByte() }

    private val folder by lazy { File(place.directory, "saved").apply(File::mkdirs) }

    /** The one file of an email, in a reader. */
    private class Attached(val reader: ReaderViewModel, val message: ULong, val file: AttachedFile) {
        val id = FileId(message, file.id)
        val states get() = reader.uiState
        val state get() = states.value

        fun open() = reader.files.open(message, file)

        fun share() = reader.files.share(message, file)

        fun save(to: SavedFile) = reader.files.save(message, file, to)

        fun stop() = reader.files.stop(id)

        /** Once it is here for another app. */
        suspend fun ready() = states.until { it.ready.isNotEmpty() }.ready.single()

        /** Once some of it is here. */
        suspend fun written() = (states.until { (it.files[id] as? FileState.Getting)?.written?.let { written -> written > 0uL } == true }.files[id] as FileState.Getting).written
    }

    private suspend fun MailRepository.attached(subject: String): Attached {
        val reader = readerOf(subject)
        val message = reader.uiState.until { it.newest?.attachments?.isNotEmpty() == true && it.fetching.isEmpty() }.newest!!
        return Attached(reader, message.id, message.attachments.single())
    }

    /** With a file that is still on its server. */
    private fun onServer(test: suspend Attached.(MailRepository, FakeMailServer) -> Unit) = onMain {
        FakeMailServer("secret").use { server ->
            server.inbox += "A file"
            server.letters[1] = ServedLetter.withFile("Notes.pdf", content)
            val mail = place.open()
            mail.signedIn(server)
            mail.attached("A file").test(mail, server)
        }
    }

    @Test
    fun aFileIsLentUnderItsOwnNameAndGoesWhenTheUserIsBack() = onMain {
        val mail = place.open(samples = 50u)
        val session = SessionViewModel(mail)
        mail.attached("Invoice 218").run {
            open()
            val ready = ready()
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
            assertTrue(state.ready.isEmpty() && ready.copy.exists())
            session.isOnScreen(true)
            eventually { place.copied.isEmpty() }
            session.isOnScreen(false)

            // The app it is shared with may read it later.
            share()
            val shared = ready()
            assertTrue(shared.isShared)
            reader.files.handedOver(shared)
            mail.takeBackCopies()
            assertEquals(listOf(shared.copy), place.copied)
        }
        // Until the app starts anew.
        place.open().inbox()
        assertTrue(place.copied.isEmpty())
    }

    @Test
    fun aProgramIsNeverOpenedButCanBeShared() = onMain {
        val its = place.open(samples = 50u).attached("Invoice 218")
        val program = Attached(its.reader, its.message, its.file.copy(opens = false))
        program.open()
        program.share()
        assertTrue(program.ready().isShared)
    }

    @Test
    fun aFileOnTheServerShowsHowFarItIsAndComesWhole() = onServer { _, server ->
        assertFalse(file.here)
        val goesOn = server.filesStall()
        open()
        val written = written()
        assertTrue("$written", written < file.size)
        goesOn.countDown()
        assertArrayEquals(content, ready().copy.readBytes())
        assertEquals(null, state.files[id])
        // It says that it is on this phone now.
        states.until { it.newest?.attachments?.single()?.here == true }
    }

    @Test
    fun aDownloadThatIsStoppedOrLeftEndsAtOnceAndLeavesNothing() = onServer { _, server ->
        for (isLeft in listOf(false, true)) {
            val goesOn = server.filesStall()
            val asked = server.chunksAsked
            open()
            written()
            eventually { server.chunksAsked == asked + 2 }
            // While the server still holds on to the chunk that is on its way.
            if (isLeft) reader.leave() else stop()
            if (!isLeft) assertEquals(null, state.files[id])
            goesOn.countDown()
            eventually { place.copied.isEmpty() && server.imapClients == 0 }
            assertEquals("No more is asked for.", asked + 2, server.chunksAsked)
            assertTrue(state.ready.isEmpty())
            if (!isLeft) assertEquals(null, state.files[id])
        }
    }

    @Test
    fun aSecondTapOnAFileOnItsWayChangesNothing() = onServer { _, server ->
        val goesOn = server.filesStall()
        share()
        written()
        open()
        // Nor is an empty file left that looks saved.
        save(OtherApp(folder).created("Mine.pdf"))
        eventually { folder.list()?.isEmpty() == true }
        assertEquals(1, server.imapClients)
        goesOn.countDown()
        states.until { it.newest?.attachments?.single()?.here == true }
        val ready = ready()
        assertTrue(ready.isShared)
        assertArrayEquals(content, ready.copy.readBytes())
        assertEquals(listOf(ready.copy), place.copied)
    }

    @Test
    fun aFailureAfterAStopIsNotShown() = onServer { _, _ ->
        val app = OtherApp(folder)
        val goesOn = app.stalls()
        place.passwords.removeAll()
        save(app.created("Mine.pdf"))
        eventually { app.isAskedToDelete }
        stop()
        goesOn.countDown()
        eventually { folder.list()?.isEmpty() == true }
        delay(200)
        assertEquals(null, state.files[id])
    }

    @Test
    fun aReaderLeftAtAnyMomentLeavesNoCopy() = onMain {
        val mail = place.open(samples = 50u)
        for (moment in 0L..30L) {
            mail.attached("Invoice 218").run {
                open()
                delay(moment)
                reader.leave()
            }
        }
        // One that had just come waited to be opened.
        eventually {
            mail.takeBackCopies()
            place.copied.isEmpty()
        }
    }

    @Test
    fun aFileThatCannotBeGotSaysWhyAndCanBeTriedAgain() = onServer { mail, _ ->
        val account = mail.read { it.accounts().single().id }
        place.passwords.removeAll()
        open()
        val failed = states.until { it.files[id] is FileState.Failed }.files[id] as FileState.Failed
        assertEquals(NO_PASSWORD, failed.reason)
        assertTrue(place.copied.isEmpty())
        place.passwords.save(account, "secret")
        open()
        states.until { it.ready.isNotEmpty() && it.files[id] == null }
    }

    @Test
    fun aFileIsSavedWhereTheUserPutsIt() = onServer { mail, _ ->
        save(OtherApp(folder).created("Mine.pdf"))
        assertSaved(mail)
    }

    @Test
    fun aFileIsSavedThoughTheReaderWasLeft() = onServer { mail, server ->
        val goesOn = server.filesStall()
        save(OtherApp(folder).created("Mine.pdf"))
        written()
        reader.leave()
        goesOn.countDown()
        assertSaved(mail)
    }

    private suspend fun assertSaved(mail: MailRepository) {
        assertEquals(Words.Own(R.string.saved, Words.Said("Notes.pdf")), mail.nextTold())
        assertArrayEquals(content, File(folder, "Mine.pdf").readBytes())
        eventually { place.copied.isEmpty() }
    }

    @Test
    fun aFileThatCannotBeSavedSaysSoAndLeavesNoneEmpty() = onServer { mail, _ ->
        place.passwords.removeAll()
        for (isLeft in listOf(false, true)) {
            save(OtherApp(folder).created("Mine.pdf"))
            if (isLeft) reader.leave()
            // Over whichever screen is there, once that isn't the reader.
            val told = if (isLeft) mail.nextTold() else states.until { it.files[id] is FileState.Failed }.files[id].let { (it as FileState.Failed).reason }
            assertEquals(NO_PASSWORD, told)
            eventually { folder.list()?.isEmpty() == true }
        }
    }

    private companion object {
        val NO_PASSWORD = Words.Said("This phone no longer has the password of bea@example.org.")
    }
}
