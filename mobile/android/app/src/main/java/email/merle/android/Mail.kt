package email.merle.android

import android.app.Application
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import email.merle.core.Folder
import email.merle.core.FolderRole
import email.merle.core.InboxTab
import email.merle.core.KeyDecision
import email.merle.core.Listed
import email.merle.core.MailAccount
import email.merle.core.MailException
import email.merle.core.MailStore
import email.merle.core.OpenedMessage
import email.merle.core.SenderKey
import email.merle.core.ThreadSummary
import email.merle.core.Undoable
import java.io.File
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext

/** How many rows are asked for at once, and how far from the row on screen they are kept. */
const val PAGE = 50
const val KEPT = 150

sealed interface Line {
    data class Day(val date: LocalDate) : Line

    data class Thread(val id: ULong) : Line
}

/** [listed], newest first, with a heading above the first conversation of each day. */
fun linesOf(listed: List<Listed>, zone: ZoneId): List<Line> = buildList(listed.size + listed.size / 8) {
    var day: LocalDate? = null
    var start = Instant.MAX
    var end = Instant.MIN
    for (conversation in listed) {
        val date = conversation.date
        if (date != null && (date < start || date >= end)) {
            val its = date.atZone(zone).toLocalDate()
            start = its.atStartOfDay(zone).toInstant()
            end = its.plusDays(1).atStartOfDay(zone).toInstant()
            if (its != day) add(Line.Day(its))
            day = its
        }
        add(Line.Thread(conversation.id))
    }
}

/** What went wrong, as a sentence to show. */
val Exception.words: String get() = message?.takeIf(String::isNotEmpty) ?: toString()

/** What the app just did, and the change to take back where there is one. */
class Notice(val text: String, val change: Undoable? = null)

/** A mailbox as the list shows it: its lines from top to bottom, and the rows near the ones on screen. */
data class ListState(
    val isOpening: Boolean = true,
    val failure: String? = null,
    val account: MailAccount? = null,
    val folders: List<Folder> = emptyList(),
    val tabs: List<InboxTab> = emptyList(),
    val folder: Folder? = null,
    val tab: InboxTab? = null,
    val lines: List<Line> = emptyList(),
    val rows: Map<ULong, ThreadSummary> = emptyMap(),
    val notice: Notice? = null,
) {
    /** The conversations of the page around the line at [position]. */
    fun pageAt(position: Int): List<ULong> = threads(position / PAGE * PAGE, position / PAGE * PAGE + PAGE)

    /** With [found], and without the rows far from [position] once there are many. */
    fun with(found: List<ThreadSummary>, position: Int): ListState {
        val all = rows + found.associateBy(ThreadSummary::id)
        if (all.size <= 2 * KEPT) return copy(rows = all)
        val near = threads(position - KEPT, position + KEPT).toSet()
        return copy(rows = all.filterKeys(near::contains))
    }

    private fun threads(from: Int, to: Int): List<ULong> =
        lines.subList(from.coerceIn(0, lines.size), to.coerceIn(0, lines.size)).mapNotNull { (it as? Line.Thread)?.id }
}

/** The mail on this phone and what is open of it. Every call into the Rust side blocks, so none is made here. */
class Mail(application: Application) : AndroidViewModel(application) {
    private val states = MutableStateFlow(ListState())
    val list: StateFlow<ListState> = states.asStateFlow()
    private val readers = MutableStateFlow<ReaderState?>(null)
    val reader: StateFlow<ReaderState?> = readers.asStateFlow()

    private var store: MailStore? = null
    private val refreshing = Mutex()
    private val loading = mutableSetOf<ULong>()

    init {
        attempt({ failure -> states.update { it.copy(isOpening = false, failure = failure) } }) {
            val directory = File(application.noBackupFilesDir, "mail").apply { mkdirs() }
            val opened = withContext(Dispatchers.IO) {
                MailStore.open(File(directory, "mail.db").path, StoreKey(File(directory, "key")).load()).also(::addSampleMail)
            }
            store = opened
            val first = withContext(Dispatchers.IO) {
                val folders = opened.folders()
                val tabs = opened.tabs()
                ListState(
                    account = opened.accounts().firstOrNull(),
                    folders = folders,
                    tabs = tabs,
                    folder = folders.firstOrNull { it.role == FolderRole.INBOX } ?: folders.firstOrNull(),
                    tab = tabs.firstOrNull(),
                )
            }
            states.value = first
            read(opened)
            states.update { it.copy(isOpening = false) }
        }
    }

    fun choose(folder: Folder) {
        states.update { it.copy(folder = folder, lines = emptyList(), rows = emptyMap()) }
        refresh()
    }

    fun choose(tab: InboxTab) {
        states.update { it.copy(tab = tab, lines = emptyList(), rows = emptyMap()) }
        refresh()
    }

    /** Reads the folders and the list again, and the row of [thread], which something changed. */
    fun refresh(thread: ULong? = null) = withStore { read(it, thread) }

    private suspend fun read(store: MailStore, thread: ULong? = null) = refreshing.withLock {
        val folder = states.value.folder ?: return@withLock
        val tab = states.value.tab.takeIf { folder.role == FolderRole.INBOX }
        withContext(Dispatchers.IO) {
            val folders = store.folders()
            val lines = linesOf(store.conversations(folder.id, tab?.id), ZoneId.systemDefault())
            val changed = thread?.let { store.threads(folder.id, listOf(it)) }.orEmpty()
            states.update { now ->
                if (now.folder?.id != folder.id || (tab != null && now.tab != tab)) return@update now
                val kept = if (thread == null) now.rows else now.rows - thread
                now.copy(
                    folders = folders,
                    folder = folders.firstOrNull { it.id == folder.id },
                    lines = lines,
                    rows = kept + changed.associateBy(ThreadSummary::id),
                )
            }
        }
    }

    /** Loads the rows around the one at [position]. */
    fun show(position: Int) {
        val state = states.value
        val folder = state.folder ?: return
        val wanted = state.pageAt(position).filter { it !in state.rows && it !in loading }
        if (wanted.isEmpty()) return
        loading += wanted
        withStore { store ->
            try {
                val found = withContext(Dispatchers.IO) { store.threads(folder.id, wanted) }
                states.update { if (it.folder?.id == folder.id) it.with(found, position) else it }
            } finally {
                loading -= wanted.toSet()
            }
        }
    }

    fun archive(thread: ULong) = move(thread, R.string.archived) { store, folder -> store.archive(folder, thread) }

    fun trash(thread: ULong) = move(thread, R.string.moved_to_trash) { store, folder -> store.trash(folder, thread) }

    private fun move(thread: ULong, done: Int, move: (MailStore, ULong) -> Undoable) {
        val folder = states.value.folder ?: return
        close()
        withStore { store ->
            val change = withContext(Dispatchers.IO) { move(store, folder.id) }
            say(getApplication<Application>().getString(done), change)
            read(store, thread)
        }
    }

    fun undo(change: Undoable) = withStore { store ->
        withContext(Dispatchers.IO) { store.undo(change) }
        read(store)
    }

    fun say(text: String, change: Undoable? = null) = states.update { it.copy(notice = Notice(text, change)) }

    fun heard(notice: Notice) = states.update { if (it.notice === notice) it.copy(notice = null) else it }

    // The reader

    /**
     * Opens a conversation: its newest email and the newest unread ones, which are then read. Going back meanwhile
     * doesn't stop it, so that the list shows what was read.
     */
    fun open(thread: ULong) {
        val folder = states.value.folder ?: return
        readers.value = ReaderState(thread, folder)
        inReader(thread) { store ->
            val conversation = store.conversation(folder.id, thread)
            val opened = opensWith(conversation.messages).associate { message ->
                val shown = store.openMessage(message.id, false)
                if (message.unread) store.markRead(message.folder, message.id, true)
                message.id to shown
            }
            val change: (ReaderState) -> ReaderState = { it.copy(conversation = conversation, opened = opened) }
            change
        }
    }

    fun close() {
        readers.value = null
    }

    fun open(reader: ReaderState, message: ULong) = inReader(reader.thread) { store ->
        val shown = store.openMessage(message, false)
        val change: (ReaderState) -> ReaderState = { it.copy(opened = it.opened + (message to shown)) }
        change
    }

    fun showAll() = readers.update { it?.copy(showsAll = true) }

    fun loadImages(reader: ReaderState, message: OpenedMessage) = inReader(reader.thread) { store ->
        val shown = store.openMessage(message.id, true)
        val change: (ReaderState) -> ReaderState = { it.copy(opened = it.opened + (message.id to shown)) }
        change
    }

    fun alwaysLoadImages(reader: ReaderState, message: OpenedMessage) = inReader(reader.thread) { store ->
        store.alwaysLoadImages(message.sender.email, true)
        reopened(store, reader)
    }

    /** Records the decision and reads every open email again, as it changes what their signatures are worth. */
    fun decide(reader: ReaderState, key: SenderKey, decision: KeyDecision) = inReader(reader.thread) { store ->
        val refused = try {
            store.decideKey(key.email, key.fingerprint, decision)
            null
        } catch (error: MailException) {
            error.words
        }
        val reopened = reopened(store, reader)
        val change: (ReaderState) -> ReaderState = { reopened(it).copy(failure = refused) }
        change
    }

    private fun reopened(store: MailStore, reader: ReaderState): (ReaderState) -> ReaderState {
        val shown = reader.opened.mapValues { (id, message) -> store.openMessage(id, message.images.areLoaded) }
        return { it.copy(opened = it.opened + shown) }
    }

    fun star(reader: ReaderState) = inReader(reader.thread) { store ->
        store.setStarred(reader.folder.id, reader.thread, reader.conversation?.starred != true)
        val conversation = store.conversation(reader.folder.id, reader.thread)
        val change: (ReaderState) -> ReaderState = { it.copy(conversation = conversation) }
        change
    }

    fun markUnread(reader: ReaderState) {
        val newest = reader.conversation?.messages?.lastOrNull { it.folder == reader.folder.id } ?: return
        close()
        withStore { store ->
            withContext(Dispatchers.IO) { store.markRead(newest.folder, newest.id, false) }
            read(store, reader.thread)
        }
    }

    /** Does [work] off the main thread and changes the reader with its result, if it still shows [thread]. */
    private fun inReader(thread: ULong, work: (MailStore) -> (ReaderState) -> ReaderState) {
        val fail = { failure: String -> readers.update { if (it?.thread == thread) it.copy(failure = failure) else it } }
        attempt(fail) {
            val store = store ?: return@attempt
            val change = withContext(Dispatchers.IO) { work(store) }
            readers.update { if (it?.thread == thread) change(it.copy(failure = null)) else it }
            read(store, thread)
        }
    }

    private fun withStore(work: suspend (MailStore) -> Unit) = attempt(::say) { store?.let { work(it) } }

    private fun attempt(fail: (String) -> Unit, work: suspend () -> Unit) = viewModelScope.launch {
        try {
            work()
        } catch (stopped: CancellationException) {
            throw stopped
        } catch (error: Exception) {
            fail(error.words)
        }
    }

    override fun onCleared() {
        store?.close()
    }
}
