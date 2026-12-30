package email.merle.android

import androidx.lifecycle.SavedStateHandle
import androidx.test.platform.app.InstrumentationRegistry
import email.merle.android.data.MailRepository
import email.merle.android.data.Passwords
import email.merle.android.list.MailListViewModel
import email.merle.core.FolderRole
import java.io.File
import java.util.UUID
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.rules.ExternalResource

/** A place of its own for each test, whose store and passwords are no other's and not the app's. */
class TestMail : ExternalResource() {
    private val parent = File(InstrumentationRegistry.getInstrumentation().targetContext.cacheDir, "tests")
    val directory = File(parent, UUID.randomUUID().toString())
    val passwords = Passwords(directory, "test-password-key")

    override fun before() {
        directory.mkdirs()
    }

    override fun after() {
        parent.deleteRecursively()
    }

    fun open(samples: UInt = 0u, key: ByteArray = KEY) = MailRepository(directory, passwords, { key }) { if (samples > 0u) it.addSampleMail(samples) }
}

val KEY = ByteArray(32) { 0x11 }

/** View models belong to the main thread. */
fun onMain(test: suspend CoroutineScope.() -> Unit) = runBlocking(Dispatchers.Main, test)

suspend fun MailRepository.list(saved: SavedStateHandle = SavedStateHandle()) = MailListViewModel(this, read { it.accounts().single() }, saved)

suspend fun MailRepository.inbox(): ULong = read { store -> store.folders().first { it.role == FolderRole.INBOX }.id }

suspend fun eventually(holds: suspend () -> Boolean) = withTimeout(10_000) { while (!holds()) delay(50) }

suspend fun <S> StateFlow<S>.until(holds: (S) -> Boolean): S = withTimeout(30_000) { first(holds) }
