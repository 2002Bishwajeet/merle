package email.merle.android.data

import email.merle.core.AnswerKind
import email.merle.core.DraftFile
import email.merle.core.MailAccount
import email.merle.core.MailStore
import email.merle.core.OpenedMessage
import email.merle.core.Servers
import email.merle.core.SyncNews
import email.merle.core.SyncWatcher
import email.merle.core.Syncing
import email.merle.core.Writing
import java.io.File
import java.io.IOException
import java.util.UUID
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.channels.BufferOverflow
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.flow.receiveAsFlow
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext

private const val ATTACHING = "attaching-"

/**
 * The mail in [directory], open for as long as the app runs. Every call into the Rust side blocks, so none is made on
 * the main thread, and what waits for a server doesn't hold up what reads the store.
 */
open class MailRepository(
    private val directory: File,
    private val passwords: Passwords = Passwords(directory),
    private val key: () -> ByteArray = StoreKey(File(directory, "key"))::load,
    private val prepare: (MailStore) -> Unit = {},
) {
    private val opening = Mutex()
    private var store: MailStore? = null
    private val syncing = Mutex()
    @Volatile private var running: Syncing? = null
    private val changes = MutableSharedFlow<Unit>(extraBufferCapacity = 1, onBufferOverflow = BufferOverflow.DROP_OLDEST)

    /** Says that mail changed, by the user or by a sync; once for changes that come faster than they are heard. */
    val changed: SharedFlow<Unit> = changes.asSharedFlow()

    private val problems = Channel<Words>(8, BufferOverflow.DROP_OLDEST)

    /** What went wrong while nobody was asking, as a change the server didn't take. It waits for a screen to tell it. */
    val told: Flow<Words> = problems.receiveAsFlow()

    suspend fun <T> read(work: (MailStore) -> T): T = withContext(Dispatchers.IO) { work(opened()) }

    /** Does [work] and says so, even when whoever asked for it is gone by then. A running sync takes it to the server. */
    suspend fun <T> change(work: (MailStore) -> T): T = read { store ->
        try {
            work(store)
        } finally {
            running?.wake()
            changes.tryEmit(Unit)
        }
    }

    /** Signs in to both servers, then keeps the account and its password. */
    open suspend fun signIn(email: String, password: String, servers: Servers): ULong = read { store ->
        val known = store.accounts().map(MailAccount::id)
        val account = store.addAccount(email, password, servers)
        try {
            passwords.save(account, password)
        } catch (error: Exception) {
            if (account !in known) store.removeAccount(account)
            throw error
        }
        account
    }

    /** Signs in to an account's own servers again, with a new password that is then kept. */
    suspend fun signInAgain(account: ULong, password: String) = read { store ->
        store.signInAgain(account, password)
        passwords.save(account, password)
    }

    /**
     * Keeps [account] in step with its server until it is cancelled, and tells [hear] how it goes. One runs at a
     * time: another waits until the last has stopped.
     */
    suspend fun sync(account: ULong, hear: (SyncNews) -> Unit) = syncing.withLock {
        val news = Channel<SyncNews>(Channel.UNLIMITED)
        try {
            read { running = it.startSync(account, passwords.load(account), Feed(news)) }
            for (one in news) {
                if (one is SyncNews.Inbox || one is SyncNews.Changed || one is SyncNews.InStep || one is SyncNews.Sent || one is SyncNews.NotSent) changes.tryEmit(Unit)
                hear(one)
            }
        } finally {
            withContext(NonCancellable + Dispatchers.IO) {
                running?.stop()
                running = null
            }
        }
    }

    /** Checks every folder for new mail now. */
    suspend fun checkNow() = withContext(Dispatchers.IO) { running?.refresh() }

    /** Shows what the user should be told once, over whichever screen is there. */
    fun tell(words: Words) {
        problems.trySend(words)
    }

    open suspend fun openMessage(id: ULong, loadImages: Boolean): OpenedMessage = read { it.openMessage(id, loadImages) }

    /** Gets the text of an email that isn't here yet. */
    open suspend fun download(message: ULong, account: ULong) = read { it.download(message, passwords.load(account)) }

    /** The answer to [message]. A forward gets the files that are still on the server. */
    suspend fun answer(message: ULong, kind: AnswerKind, account: ULong): Writing = read { store ->
        val password = if (kind == AnswerKind.FORWARD) runCatching { passwords.load(account) }.getOrNull() else null
        store.answer(message, kind, password)
    }

    /** Attaches a copy of [picked] to the message being written. */
    suspend fun attach(writing: Writing, picked: PickedFile): DraftFile = read {
        val name = picked.name
        val copy = File(directory, "$ATTACHING${UUID.randomUUID()}")
        try {
            picked.copyTo(copy)
            writing.attach(name, copy.path)
        } catch (error: IOException) {
            throw Unreadable(name, error)
        } finally {
            copy.delete()
        }
    }

    private suspend fun opened(): MailStore = opening.withLock {
        store ?: run {
            directory.mkdirs()
            // Copies the app was ended over.
            directory.listFiles { file -> file.name.startsWith(ATTACHING) }?.forEach(File::delete)
            val opened = MailStore.open(File(directory, "mail.db").path, key())
            if (opened.accounts().isEmpty()) passwords.removeAll()
            prepare(opened)
            opened.also { store = it }
        }
    }
}

/** Hands a sync's news on in order, from the sync's own thread. */
private class Feed(private val news: Channel<SyncNews>) : SyncWatcher {
    override fun heard(news: SyncNews) {
        this.news.trySend(news)
    }
}

/** A picked file that the app it is in didn't hand over. */
class Unreadable(val name: String, cause: Exception) : Exception(cause)
