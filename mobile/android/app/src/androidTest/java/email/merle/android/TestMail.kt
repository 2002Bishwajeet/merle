package email.merle.android

import androidx.compose.runtime.snapshots.Snapshot
import androidx.lifecycle.SavedStateHandle
import androidx.test.platform.app.InstrumentationRegistry
import email.merle.android.data.FileCopies
import email.merle.android.data.MailRepository
import email.merle.android.data.Passwords
import email.merle.android.list.MailListViewModel
import email.merle.android.reader.ReaderViewModel
import email.merle.core.FolderRole
import email.merle.core.Listed
import java.io.File
import java.util.UUID
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.rules.ExternalResource

/** A place of its own for each test, whose store and passwords are no other's and not the app's. */
class TestMail : ExternalResource() {
    private val parent = File(InstrumentationRegistry.getInstrumentation().targetContext.cacheDir, "tests")
    val directory = File(parent, UUID.randomUUID().toString())
    val passwords = Passwords(directory, "test-password-key")
    private val lent = File(InstrumentationRegistry.getInstrumentation().targetContext.cacheDir, "opened")
    private val copies = File(lent, UUID.randomUUID().toString())

    /** The copies made for other apps that are still there. */
    val copied: List<File> get() = copies.listFiles().orEmpty().flatMap { it.listFiles().orEmpty().asIterable() }

    override fun before() {
        directory.mkdirs()
    }

    override fun after() {
        parent.deleteRecursively()
        lent.deleteRecursively()
    }

    fun open(samples: UInt = 0u, key: ByteArray = KEY) = MailRepository(directory, passwords, { key }, { if (samples > 0u) it.addSampleMail(samples) }, FileCopies(copies))
}

val KEY = ByteArray(32) { 0x11 }

/**
 * View models belong to the main thread. What is typed in one's fields is heard of as it is below a screen. A test that
 * waits for what never comes fails.
 */
fun onMain(test: suspend CoroutineScope.() -> Unit) = runBlocking(Dispatchers.Main) {
    val written = Channel<Unit>(Channel.CONFLATED)
    val observer = Snapshot.registerGlobalWriteObserver { written.trySend(Unit) }
    val telling = launch { for (one in written) Snapshot.sendApplyNotifications() }
    try {
        withTimeout(120_000) { test() }
    } finally {
        observer.dispose()
        telling.cancel()
    }
}

suspend fun MailRepository.list(saved: SavedStateHandle = SavedStateHandle()) = MailListViewModel(this, read { it.accounts().single() }, saved)

suspend fun MailRepository.inbox(): ULong = read { store -> store.folders().first { it.role == FolderRole.INBOX }.id }

/** A reader of the newest conversation of the inbox, or of the folder with this [role], that is about [subject]. */
suspend fun MailRepository.readerOf(subject: String, role: FolderRole = FolderRole.INBOX): ReaderViewModel {
    val (folder, thread) = read { store ->
        val folder = store.folders().first { it.role == role }.id
        val threads = store.threads(folder, store.conversations(folder, null).take(200).map(Listed::id))
        folder to threads.first { it.subject == subject }.id
    }
    return ReaderViewModel(this, folder, thread)
}

/** Signs in to [server], and syncs until all it has is on this phone. */
suspend fun MailRepository.signedIn(server: FakeMailServer) {
    signIn("bea@example.org", "secret", server.servers)
    syncUntil(this) { read { store -> store.folders().firstOrNull { it.role == FolderRole.INBOX }?.let { store.conversations(it.id, null).size } } == server.inbox.size }
}

/** Syncs until that [holds], and no longer. */
suspend fun syncUntil(mail: MailRepository, holds: suspend () -> Boolean) = coroutineScope {
    val account = mail.read { it.accounts().single().id }
    val sync = launch { mail.sync(account) {} }
    eventually(holds)
    sync.cancelAndJoin()
}

suspend fun eventually(holds: suspend () -> Boolean) = withTimeout(10_000) { while (!holds()) delay(50) }

suspend fun <S> StateFlow<S>.until(holds: (S) -> Boolean): S = withTimeout(30_000) { first(holds) }

/** What the user is told next. */
suspend fun MailRepository.nextTold() = withTimeout(30_000) { told.first() }.words
