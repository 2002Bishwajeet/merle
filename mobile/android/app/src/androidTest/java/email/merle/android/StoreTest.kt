package email.merle.android

import android.net.Uri
import androidx.compose.ui.text.LinkAnnotation
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import email.merle.android.data.StoreKey
import email.merle.android.data.addSampleMail
import email.merle.android.data.words
import email.merle.android.list.KEPT
import email.merle.android.list.Line
import email.merle.android.list.MailListUiState
import email.merle.android.list.PAGE
import email.merle.android.list.linesOf
import email.merle.android.reader.ReaderUiState
import email.merle.android.reader.linked
import email.merle.android.reader.opens
import email.merle.android.reader.opensWith
import email.merle.android.reader.read
import email.merle.core.Body
import email.merle.core.FolderRole
import email.merle.core.KeyState
import email.merle.core.Listed
import email.merle.core.MailException
import email.merle.core.MailStore
import email.merle.core.MessageSummary
import email.merle.core.Person
import email.merle.core.ThreadSummary
import email.merle.core.TrustTone
import java.io.File
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneOffset
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class StoreTest {
    private val directory = File(InstrumentationRegistry.getInstrumentation().targetContext.cacheDir, "store-test")
    private val database = File(directory, "mail.db").path

    @Before
    fun startEmpty() {
        directory.deleteRecursively()
        directory.mkdirs()
    }

    @Test
    fun anEncryptedEmailOpensChecked() = withSampleMail { store ->
        val inbox = store.folders().first { it.role == FolderRole.INBOX }
        val ids = store.conversations(inbox.id, null).take(PAGE).map(Listed::id)
        val ines = store.threads(inbox.id, ids).first { it.person.name.startsWith("Inès") }
        assertTrue(ines.unread && ines.encrypted)
        val opened = store.openMessage(store.conversation(inbox.id, ines.id).messages.last().id, false)
        assertTrue((opened.body as Body.Text).text.contains("Madame Roy"))
        assertEquals("Encrypted · Signed by ines@example.org · Subject not signed", opened.protection?.line)
        assertEquals(TrustTone.UNCHECKED, opened.protection?.tone)
        assertEquals(KeyState.CHECKED, opened.protection?.key?.state)
    }

    @Test
    fun anUnfoldedEmailIsReadOnceOpened() = withSampleMail { store ->
        val inbox = store.folders().first { it.role == FolderRole.INBOX }
        val ids = store.conversations(inbox.id, null).take(PAGE).map(Listed::id)
        val nora = store.threads(inbox.id, ids).first { it.person.name.startsWith("Nora") }
        fun first() = store.conversation(inbox.id, nora.id).messages.first { it.folder == inbox.id }
        store.markRead(inbox.id, first().id, false)
        assertTrue(first().unread)
        store.read(first())
        assertFalse(first().unread)
    }

    @Test
    fun earlierEmailsAreFoldedUntilAskedFor() = withSampleMail { store ->
        val inbox = store.folders().first { it.role == FolderRole.INBOX }
        val ids = store.conversations(inbox.id, null).take(PAGE).map(Listed::id)
        val nora = store.threads(inbox.id, ids).first { it.person.name.startsWith("Nora") }
        val conversation = store.conversation(inbox.id, nora.id)
        val newest = store.openMessage(conversation.messages.last().id, false)
        val reader = ReaderUiState(inbox, conversation, mapOf(newest.id to newest))
        assertEquals(6, conversation.messages.size)
        assertEquals(4, reader.parts.size)
        assertEquals(ReaderUiState.Part.More(3), reader.parts[1])
        assertEquals(6, reader.copy(showsAll = true).parts.size)
    }

    @Test
    fun aLongConversationOpensOnlyItsNewestUnreadEmails() {
        val someone = Person("Ada", "ada@example.org", "A", 0u)
        val messages = List(100) { MessageSummary(it.toULong(), 1uL, someone, null, "", false, it != 98) }
        assertEquals(listOf(94uL, 95uL, 96uL, 97uL, 99uL), opensWith(messages).map(MessageSummary::id))
        assertEquals(emptyList<MessageSummary>(), opensWith(emptyList()))
    }

    @Test
    fun daysHeadTheirConversations() {
        val noon = Instant.parse("2026-12-08T12:00:00Z")
        val listed = listOf(noon, noon.minusSeconds(3_600), noon.minusSeconds(86_400), null).mapIndexed { n, date -> Listed(n.toULong(), date) }
        val expected = listOf(
            Line.Day(LocalDate.of(2026, 12, 8)), Line.Thread(0u), Line.Thread(1u),
            Line.Day(LocalDate.of(2026, 12, 7)), Line.Thread(2u), Line.Thread(3u),
        )
        assertEquals(expected, linesOf(listed, ZoneOffset.UTC))
    }

    @Test
    fun rowsFarFromTheScreenAreLetGo() {
        val state = (0 until 1_000 step PAGE).fold(MailListUiState(lines = List(1_000) { Line.Thread(it.toULong()) })) { state, position ->
            state.with(state.pageAt(position).map(::row), position)
        }
        assertFalse(0uL in state.rows)
        assertTrue(990uL in state.rows)
        assertTrue(state.rows.size <= 2 * KEPT)
    }

    @Test
    fun onlyAddressesOfTheWebBecomeLinks() {
        val text = linked("See https://example.org/a or file:///etc/passwd or notes.txt")
        val links = text.getLinkAnnotations(0, text.length).map { (it.item as LinkAnnotation.Url).url }
        assertEquals(listOf("https://example.org/a"), links)
        assertFalse(opens(Uri.parse("intent://scan/#Intent;end")))
    }

    private fun row(id: ULong) = ThreadSummary(id, Person("Ada", "ada@example.org", "A", 0u), null, null, "", false, 1uL, false, false)

    private fun withSampleMail(test: (MailStore) -> Unit) = MailStore.open(database, ByteArray(32) { 0x11 }).use { store ->
        addSampleMail(store)
        test(store)
    }

    @Test
    fun theKeyIsTheSameAgainAndIsNotInItsFile() {
        val file = File(directory, "key")
        val key = StoreKey(file).load()
        assertEquals(32, key.size)
        assertArrayEquals(key, StoreKey(file).load())
        assertFalse(file.readBytes().toList().windowed(key.size).contains(key.toList()))
    }

    @Test
    fun anotherKeyDoesNotOpenTheStore() {
        MailStore.open(database, ByteArray(32) { 0x11 }).close()
        val refused = assertThrows(MailException.WrongKey::class.java) { MailStore.open(database, ByteArray(32) { 0x22 }) }
        assertEquals("The key on this phone doesn't open this mail store.", refused.words)
    }
}
