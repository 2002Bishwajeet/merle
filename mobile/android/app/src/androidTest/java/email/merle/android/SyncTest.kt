package email.merle.android

import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import email.merle.core.Body
import email.merle.core.FolderRole
import email.merle.core.Listed
import email.merle.core.MailStore
import email.merle.core.Servers
import java.io.File
import java.io.IOException
import java.net.Socket
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith

/**
 * Against the test mail server on the computer (scripts/fixture/up.sh and seed.sh), which the phone reaches after
 * `adb reverse tcp:31993 tcp:31993` and the same for 31465. Skipped while it can't be reached.
 */
@RunWith(AndroidJUnit4::class)
class SyncTest {
    @Test
    fun theInboxOfAServerSyncsAndItsMailOpens() {
        assumeTrue("the test mail server can't be reached", serverIsUp())
        val directory = File(InstrumentationRegistry.getInstrumentation().targetContext.cacheDir, "sync-test")
        directory.deleteRecursively()
        directory.mkdirs()
        MailStore.open(File(directory, "mail.db").path, ByteArray(32) { 1 }).use { store ->
            val servers = Servers(HOST, IMAP.toUShort(), false, ALICE, HOST, 31465.toUShort(), false, ALICE)
            val account = store.addAccount(ALICE, PASSWORD, servers)
            store.sync(account, PASSWORD)

            val inbox = store.folders().first { it.role == FolderRole.INBOX }.id
            val rows = store.threads(inbox, store.conversations(inbox, null).map(Listed::id))
            assertTrue(rows.size > 20)
            val bodies = rows.take(20).map { row ->
                val message = store.conversation(inbox, row.id).messages.last().id
                store.download(message, PASSWORD)
                store.openMessage(message, false).body
            }
            bodies.forEach { assertNotEquals(Body.NotDownloaded, it) }
            assertTrue(bodies.any { it is Body.Html })
        }
        directory.deleteRecursively()
    }

    private fun serverIsUp() = try {
        // `adb reverse` answers even when nothing listens on the computer, then hangs up: only the server keeps quiet.
        Socket(HOST, IMAP).use { it.soTimeout = 1000; it.getInputStream().read() != -1 }
    } catch (_: java.net.SocketTimeoutException) {
        true
    } catch (_: IOException) {
        false
    }

    private companion object {
        const val HOST = "127.0.0.1"
        const val IMAP = 31993
        const val ALICE = "alice@rust-mail.test"
        const val PASSWORD = "alice-fixture-pw"
    }
}
