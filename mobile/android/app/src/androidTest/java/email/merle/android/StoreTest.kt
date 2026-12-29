package email.merle.android

import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import email.merle.core.MailException
import email.merle.core.MailStore
import java.io.File
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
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
    fun tenThousandConversationsArePaged() = MailStore.open(database, ByteArray(32) { 0x11 }).use { store ->
        addSampleMail(store)
        val inbox = store.folders().single().id
        val ids = store.threadIds(inbox)
        assertEquals(10_000, ids.size)
        val ready = InboxState.Ready(ids).with(0, store.threads(inbox, ids.take(PAGE_SIZE)))
        assertEquals("Print shop", ready.row(0)?.sender)
        assertTrue(ready.row(0)!!.unread)
        assertFalse(ready.row(PAGE_SIZE - 1)!!.unread)
    }

    @Test
    fun pagesFarFromTheScreenAreLetGo() {
        val ids = List(1_000) { it.toULong() }
        val ready = (0 until 20).fold(InboxState.Ready(ids)) { state, page -> state.with(page, emptyList()) }
        assertEquals((14..19).toSet(), ready.pages.keys)
        assertNull(ready.row(0))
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
        assertThrows(MailException.WrongKey::class.java) { MailStore.open(database, ByteArray(32) { 0x22 }) }
    }
}
