package email.merle.android.list

import androidx.annotation.StringRes
import androidx.lifecycle.SavedStateHandle
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import email.merle.android.R
import email.merle.android.data.MailRepository
import email.merle.android.data.Words
import email.merle.android.data.words
import email.merle.core.Folder
import email.merle.core.FolderRole
import email.merle.core.InboxTab
import email.merle.core.MailAccount
import email.merle.core.MailStore
import email.merle.core.ThreadSummary
import email.merle.core.Undoable
import java.time.ZoneId
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

private const val FOLDER = "folder"
private const val TAB = "tab"
private const val BETWEEN_READS = 300L
private const val CHECKING_SHOWS = 600L

/** The mailbox on screen, and what is filed out of it, from the list or from the reader over it. */
class MailListViewModel(private val mail: MailRepository, account: MailAccount, private val saved: SavedStateHandle) : ViewModel() {
    private val _uiState = MutableStateFlow(MailListUiState(account))
    val uiState: StateFlow<MailListUiState> = _uiState.asStateFlow()

    private val refreshing = Mutex()
    private val loading = mutableSetOf<ULong>()

    init {
        attempt { refresh() }
        viewModelScope.launch { mail.told.collect { say(Notice(it)) } }
        viewModelScope.launch {
            // A first sync changes the list with every message: a few reads a second keep up with it.
            mail.changed.collect {
                attempt { refresh() }.join()
                delay(BETWEEN_READS)
            }
        }
    }

    fun choose(folder: Folder) = startOver(FOLDER, folder.id.toLong()) { it.copy(folder = folder) }

    fun choose(tab: InboxTab) = startOver(TAB, tab.id) { it.copy(tab = tab) }

    private fun startOver(key: String, chosen: Any, change: (MailListUiState) -> MailListUiState) {
        saved[key] = chosen
        loading.clear()
        _uiState.update { change(it).copy(isRead = false, lines = emptyList(), rows = emptyMap()) }
        attempt { refresh() }
    }

    /** Reads everything shown again: the mailboxes, the list and the rows held. Opens on the Inbox. */
    private suspend fun refresh(): Unit = refreshing.withLock {
        val (wanted, wantedTab) = saved.get<Long>(FOLDER)?.toULong() to saved.get<String>(TAB)
        val held = _uiState.value.rows.keys
        val read = mail.read { store ->
            val folders = store.folders()
            val tabs = store.tabs()
            val folder = folders.firstOrNull { it.id == wanted } ?: folders.firstOrNull { it.role == FolderRole.INBOX } ?: folders.firstOrNull() ?: return@read null
            val tab = tabs.firstOrNull { it.id == wantedTab } ?: tabs.firstOrNull()
            val listed = store.conversations(folder.id, tab?.id?.takeIf { folder.role == FolderRole.INBOX })
            MailListUiState(
                folders = folders,
                tabs = tabs,
                folder = folder,
                tab = tab,
                lines = linesOf(listed, ZoneId.systemDefault()),
                rows = store.threads(folder.id, held.toList()).associateBy(ThreadSummary::id),
            )
        }
        // Another mailbox was chosen meanwhile, which reads its own.
        if (read == null || wanted != saved.get<Long>(FOLDER)?.toULong() || wantedTab != saved.get<String>(TAB)) return@withLock
        _uiState.update {
            it.copy(folders = read.folders, tabs = read.tabs, folder = read.folder, tab = read.tab, isRead = true, lines = read.lines, rows = it.rows - held + read.rows)
        }
    }

    /** Loads the rows around the line at [position]. */
    fun show(position: Int) {
        val state = _uiState.value
        val folder = state.folder ?: return
        val wanted = state.pageAt(position).filter { it !in state.rows && it !in loading }
        if (wanted.isEmpty()) return
        loading += wanted
        attempt {
            try {
                val found = mail.read { it.threads(folder.id, wanted) }
                _uiState.update { if (it.folder?.id == folder.id) it.with(found, position) else it }
            } finally {
                loading -= wanted.toSet()
            }
        }
    }

    /** Files [thread] of [folder], which is the reader's own when it is done there. */
    fun archive(thread: ULong, folder: ULong) = move(R.string.archived) { it.archive(folder, thread) }

    fun trash(thread: ULong, folder: ULong) = move(R.string.moved_to_trash) { it.trash(folder, thread) }

    private fun move(@StringRes done: Int, move: (MailStore) -> Undoable) = attempt {
        val change = mail.change(move)
        say(Notice(Words.Own(done), change))
        refresh()
    }

    fun undo(change: Undoable) = attempt {
        mail.change { it.undo(change) }
        refresh()
    }

    /** Marks [message] of [folder] unread, which the reader can't do itself: it closes with it. */
    fun markUnread(folder: ULong, message: ULong) = attempt { mail.change { it.markRead(folder, message, false) } }

    /** Shows that new mail is asked for. What comes is heard of from the sync. */
    fun showChecking() {
        viewModelScope.launch {
            _uiState.update { it.copy(isChecking = true) }
            delay(CHECKING_SHOWS)
            _uiState.update { it.copy(isChecking = false) }
        }
    }

    fun sayNotBuilt(@StringRes feature: Int) = say(Notice(Words.Own(R.string.not_built, Words.Own(feature))))

    private fun say(notice: Notice) = _uiState.update { it.copy(notice = notice) }

    fun heard(notice: Notice) = _uiState.update { if (it.notice === notice) it.copy(notice = null) else it }

    private fun attempt(work: suspend () -> Unit) = viewModelScope.launch {
        try {
            work()
        } catch (stopped: CancellationException) {
            throw stopped
        } catch (error: Exception) {
            say(Notice(error.words))
        }
    }
}
