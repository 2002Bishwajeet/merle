package email.merle.android

import androidx.compose.runtime.snapshots.Snapshot
import androidx.lifecycle.SavedStateHandle
import androidx.test.platform.app.InstrumentationRegistry
import email.merle.android.data.CheckPlan
import email.merle.android.data.FileCopies
import email.merle.android.data.MailRepository
import email.merle.android.data.Notice
import email.merle.android.data.Notifications
import email.merle.android.data.Passwords
import email.merle.android.list.MailListUiState
import email.merle.android.list.MailListViewModel
import email.merle.android.list.threads
import email.merle.android.reader.ReaderViewModel
import email.merle.android.session.Link
import email.merle.android.session.SessionUiState
import email.merle.android.session.SessionUiState.Phase
import email.merle.android.session.SessionViewModel
import email.merle.core.Chosen
import email.merle.core.DraftFields
import email.merle.core.Folder
import email.merle.core.FolderRole
import email.merle.core.ListAction
import email.merle.core.Listed
import email.merle.core.MailAccount
import email.merle.core.RichText
import email.merle.core.SyncNews
import email.merle.core.typedPeople
import java.io.File
import java.time.Instant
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

    fun open(samples: UInt = 0u, key: ByteArray = KEY, notifications: Notifications? = null, plan: (CheckPlan) -> Unit = {}) =
        MailRepository(directory, passwords, { key }, { if (samples > 0u) it.addSampleMail(samples) }, FileCopies(copies), notifications, plan)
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

fun MailRepository.list(saved: SavedStateHandle = SavedStateHandle()) = MailListViewModel(this, saved)

/** Of the only account. */
val SessionUiState.link: Link get() = accounts.singleOrNull()?.let { link(it.id) } ?: Link.Connecting

/** Hears [news] of the only account. */
fun SessionViewModel.hear(news: SyncNews) = hear(news, uiState.value.accounts.single().id)

/** Of [accounts] whose syncs all go like this. */
fun sessionOf(accounts: List<MailAccount>, link: Link) = SessionUiState(Phase.SignedIn, accounts, accounts.associate { it.id to link })

/** Does [action] with one conversation. */
fun MailListViewModel.act(action: ListAction, folder: ULong, thread: ULong) = act(action, listOf(Chosen(folder, thread)))

suspend fun MailRepository.snooze(folder: ULong, thread: ULong, until: Instant) = act(listOf(Chosen(folder, thread)), ListAction.Snooze(until))

/** The list once its mailbox was read. */
suspend fun MailRepository.readList(saved: SavedStateHandle = SavedStateHandle()): MailListViewModel = list(saved).also { list -> list.uiState.until(MailListUiState::isRead) }

val MailListViewModel.threads: List<Chosen> get() = uiState.value.lines.threads

fun MailListViewModel.folder(role: FolderRole): Folder = uiState.value.folders.first { it.role == role }

/** Shows [folder], and waits until it is read. */
suspend fun MailListViewModel.shows(folder: Folder) {
    choose(folder)
    uiState.until(MailListUiState::isRead)
}

/** Does [work], and gives what is said once it is through. */
suspend fun MailListViewModel.after(work: MailListViewModel.() -> Unit): Notice {
    uiState.value.notice?.let(::heard)
    work()
    return checkNotNull(uiState.until { !it.isActing && it.notice?.isWorking == false }.notice)
}

/** As the user reads it. */
val Notice.text: String get() = words.text(InstrumentationRegistry.getInstrumentation().targetContext)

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
suspend fun MailRepository.signedIn(server: FakeMailServer, email: String = "bea@example.org"): ULong {
    val account = signIn(email, "secret", server.servers)
    syncUntil(this, account) { read { store -> store.folders().firstOrNull { it.role == FolderRole.INBOX && it.account == account }?.let { store.conversations(it.id, null).size } } == server.inbox.size }
    return account
}

/** The samples of bea@example.org beside ada@example.net, whose only email is on [server]. */
suspend fun TestMail.twoAccounts(server: FakeMailServer): MailRepository = open(samples = 50u).also { mail ->
    server.inbox += "Thursday"
    mail.signedIn(server, "ada@example.net")
}

/** Syncs [account], or the only one, until that [holds], and no longer. */
suspend fun syncUntil(mail: MailRepository, only: ULong? = null, holds: suspend () -> Boolean) = coroutineScope {
    val account = only ?: mail.read { it.accounts().single().id }
    val sync = launch { mail.sync(account) {} }
    eventually(holds)
    sync.cancelAndJoin()
}

suspend fun eventually(holds: suspend () -> Boolean) = withTimeout(10_000) { while (!holds()) delay(50) }

suspend fun <S> StateFlow<S>.until(holds: (S) -> Boolean): S = withTimeout(30_000) { first(holds) }

/** Hands a message of [account] over to be sent, now or [at] a time, and gives its number. */
suspend fun MailRepository.sendFrom(account: ULong, to: String = "lin@example.org", at: Instant? = null): ULong {
    val writing = read { it.write(account) }
    return read {
        writing.change(DraftFields(typedPeople(emptyList(), to, true).people, emptyList(), emptyList(), "Lisbon", RichText("Till then.", emptyList())))
        writing.draft().id
    }.also { send(writing, at) }
}

/** What the user is told next. */
suspend fun MailRepository.nextTold() = withTimeout(30_000) { told.first() }.words
