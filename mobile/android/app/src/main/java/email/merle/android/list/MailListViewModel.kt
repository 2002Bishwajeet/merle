package email.merle.android.list

import android.app.Application
import androidx.annotation.StringRes
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import email.merle.android.MerleApplication
import email.merle.android.R
import email.merle.android.data.words
import email.merle.core.Folder
import email.merle.core.FolderRole
import email.merle.core.InboxTab
import email.merle.core.MailStore
import email.merle.core.ThreadSummary
import email.merle.core.Undoable
import java.time.ZoneId
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

/** The mailbox on screen, and what is filed out of it, from the list or from the reader over it. */
class MailListViewModel(application: Application) : AndroidViewModel(application) {
    private val mail = (application as MerleApplication).mail
    private val _uiState = MutableStateFlow(MailListUiState())
    val uiState: StateFlow<MailListUiState> = _uiState.asStateFlow()

    private val refreshing = Mutex()
    private val loading = mutableSetOf<ULong>()

    init {
        attempt({ failure -> _uiState.update { it.copy(isOpening = false, failure = failure) } }) {
            _uiState.value = mail.read { store ->
                val folders = store.folders()
                val tabs = store.tabs()
                MailListUiState(
                    account = store.accounts().firstOrNull(),
                    folders = folders,
                    tabs = tabs,
                    folder = folders.firstOrNull { it.role == FolderRole.INBOX } ?: folders.firstOrNull(),
                    tab = tabs.firstOrNull(),
                )
            }
            refresh()
            _uiState.update { it.copy(isOpening = false) }
        }
        viewModelScope.launch { mail.changed.collect { thread -> attempt { refresh(thread) } } }
    }

    fun choose(folder: Folder) {
        _uiState.update { it.copy(folder = folder, lines = emptyList(), rows = emptyMap()) }
        attempt { refresh() }
    }

    fun choose(tab: InboxTab) {
        _uiState.update { it.copy(tab = tab, lines = emptyList(), rows = emptyMap()) }
        attempt { refresh() }
    }

    /** Reads the folders and the list again, and the row of [thread], which something changed. */
    private suspend fun refresh(thread: ULong? = null) = refreshing.withLock {
        val folder = _uiState.value.folder ?: return@withLock
        val tab = _uiState.value.tab.takeIf { folder.role == FolderRole.INBOX }
        mail.read { store ->
            val folders = store.folders()
            val lines = linesOf(store.conversations(folder.id, tab?.id), ZoneId.systemDefault())
            val changed = thread?.let { store.threads(folder.id, listOf(it)) }.orEmpty()
            _uiState.update { now ->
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

    fun archive(thread: ULong) = move(thread, R.string.archived) { store, folder -> store.archive(folder, thread) }

    fun trash(thread: ULong) = move(thread, R.string.moved_to_trash) { store, folder -> store.trash(folder, thread) }

    private fun move(thread: ULong, @StringRes done: Int, move: (MailStore, ULong) -> Undoable) {
        val folder = _uiState.value.folder ?: return
        attempt { say(string(done), mail.change(thread) { move(it, folder.id) }) }
    }

    fun undo(change: Undoable) = attempt {
        mail.read { it.undo(change) }
        refresh()
    }

    /** Marks [message] of [thread] unread, which the reader can't do itself: it closes with it. */
    fun markUnread(thread: ULong, folder: ULong, message: ULong) = attempt { mail.change(thread) { it.markRead(folder, message, false) } }

    fun sayNotBuilt(@StringRes feature: Int) = say(string(R.string.not_built, string(feature)))

    private fun say(text: String, change: Undoable? = null) = _uiState.update { it.copy(notice = Notice(text, change)) }

    fun heard(notice: Notice) = _uiState.update { if (it.notice === notice) it.copy(notice = null) else it }

    private fun string(@StringRes id: Int, vararg values: Any) = getApplication<Application>().getString(id, *values)

    private fun attempt(fail: (String) -> Unit = ::say, work: suspend () -> Unit) {
        viewModelScope.launch {
            try {
                work()
            } catch (stopped: CancellationException) {
                throw stopped
            } catch (error: Exception) {
                fail(error.words)
            }
        }
    }
}
