package email.merle.android.list

import androidx.lifecycle.SavedStateHandle
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import email.merle.android.R
import email.merle.android.data.MailRepository
import email.merle.android.data.Notice
import email.merle.android.data.Unsent
import email.merle.android.data.Words
import email.merle.android.data.attempt
import email.merle.android.data.sending
import email.merle.android.data.words
import email.merle.core.Folder
import email.merle.core.FolderRole
import email.merle.core.InboxTab
import email.merle.core.MailAccount
import email.merle.core.MailStore
import email.merle.core.ThreadSummary
import email.merle.core.Undoable
import java.time.Instant
import java.time.ZoneId
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

private const val FOLDER = "folder"
private const val TAB = "tab"
private const val SCHEDULED = "scheduled"
private const val BETWEEN_READS = 300L
private const val CHECKING_SHOWS = 600L

/** The mailbox on screen, and what is filed out of it, from the list or from the reader over it. */
class MailListViewModel(private val mail: MailRepository, private val account: MailAccount, private val saved: SavedStateHandle) : ViewModel() {
    private val _uiState = MutableStateFlow(MailListUiState(account, isScheduledOpen = saved[SCHEDULED] ?: false))
    val uiState: StateFlow<MailListUiState> = _uiState.asStateFlow()

    /** The messages that came back, to say so above the list. */
    val unsent: StateFlow<List<Unsent>> = mail.unsent

    private val refreshing = Mutex()
    private val loading = mutableSetOf<ULong>()

    /** Whether a message is being written over the mail, whose own Undo would open another over it. */
    private var isWriting = false

    init {
        attempt { refresh() }
        viewModelScope.launch {
            mail.told.collect { notice ->
                // What has to be answered comes one after the other.
                if (notice.interrupts) _uiState.first { it.notice?.interrupts != true }
                say(notice)
            }
        }
        // One that went out, or was opened again, can't be undone any more.
        viewModelScope.launch {
            mail.sending.collect { sending ->
                _uiState.value.notice?.let { if (it.leaves != null && sending[it.draft] != it.leaves) heard(it) }
            }
        }
        viewModelScope.launch {
            // A first sync changes the list with every message: a few reads a second keep up with it.
            mail.changed.collect {
                attempt { refresh() }.join()
                delay(BETWEEN_READS)
            }
        }
    }

    fun choose(folder: Folder) {
        saved[SCHEDULED] = false
        startOver(FOLDER, folder.id.toLong()) { it.copy(folder = folder, isScheduledOpen = false) }
    }

    fun openScheduled() {
        saved[SCHEDULED] = true
        _uiState.update { it.copy(isScheduledOpen = true) }
        attempt { refresh() }
    }

    fun choose(tab: InboxTab) = startOver(TAB, tab.id) { it.copy(tab = tab) }

    private fun startOver(key: String, chosen: Any, change: (MailListUiState) -> MailListUiState) {
        saved[key] = chosen
        loading.clear()
        _uiState.update { change(it).copy(isRead = false, lines = emptyList(), rows = emptyMap(), draftsHere = emptyList()) }
        attempt { refresh() }
    }

    /** Reads everything shown again: the mailboxes, the list and the rows held. Opens on the Inbox. */
    private suspend fun refresh(): Unit = refreshing.withLock {
        val (wanted, wantedTab) = saved.get<Long>(FOLDER)?.toULong() to saved.get<String>(TAB)
        val held = _uiState.value.rows.keys
        val change = mail.read { store ->
            val scheduled = store.scheduled()
            val folders = store.folders()
            val tabs = store.tabs()
            val folder = folders.firstOrNull { it.id == wanted } ?: folders.firstOrNull { it.role == FolderRole.INBOX } ?: folders.firstOrNull() ?: return@read null
            val tab = tabs.firstOrNull { it.id == wantedTab } ?: tabs.firstOrNull()
            val lines = linesOf(store.conversations(folder.id, tab?.id), ZoneId.systemDefault())
            val rows = store.threads(folder.id, held.toList()).associateBy(ThreadSummary::id)
            val draftsHere = if (folder.role == FolderRole.DRAFTS) store.draftsHere(account.id) else emptyList();
            { now: MailListUiState -> now.copy(folders = folders, tabs = tabs, folder = folder, tab = tab, isRead = true, lines = lines, rows = now.rows - held + rows, draftsHere = draftsHere, scheduled = scheduled) }
        }
        // Another mailbox was chosen meanwhile, which reads its own.
        if (change == null || wanted != saved.get<Long>(FOLDER)?.toULong() || wantedTab != saved.get<String>(TAB)) return@withLock
        _uiState.update(change)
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
    fun archive(thread: ULong, folder: ULong) = move(Words.Own(R.string.archived)) { it.archive(folder, thread) }

    fun trash(thread: ULong, folder: ULong) = move(Words.Own(R.string.moved_to_trash)) { it.trash(folder, thread) }

    fun move(thread: ULong, folder: ULong, to: Folder) = move(Words.Own(R.string.moved_to, to.words)) { it.moveTo(folder, thread, to.id) }

    fun junk(thread: ULong, folder: ULong) = move(Words.Own(R.string.moved_to, Words.Own(R.string.junk))) { it.junk(folder, thread) }

    /** Takes [thread] out of the junk in [folder]; mail marked as junk elsewhere stays where it is. */
    fun notJunk(thread: ULong, folder: Folder) {
        val done = if (folder.role == FolderRole.JUNK) Words.Own(R.string.moved_to, Words.Own(R.string.inbox)) else Words.Own(R.string.marked_not_junk)
        move(done) { it.notJunk(folder.id, thread) }
    }

    /** Puts [thread] off [until] then, which is [shown] so. */
    fun snooze(thread: ULong, folder: ULong, until: Instant, shown: String) =
        change(Words.Own(R.string.snoozed_until, Words.Said(shown))) { mail.snooze(folder, thread, until) }

    private fun move(done: Words, move: (MailStore) -> Undoable) = change(done) { mail.change(move) }

    /** Does [work], then says that it is [done], with Undo where it can be taken back. */
    fun change(done: Words, work: suspend () -> Undoable) = attempt {
        val change = work()
        val canUndo = mail.read { change.canUndo() }
        say(Notice(done, change.takeIf { canUndo }))
    }

    fun undo(change: Undoable) = attempt { mail.undo(change) }

    /** Sends the message [draft], which waited for its time. */
    fun sendNow(draft: ULong) = attempt { mail.sendNow(draft) }

    /** Sends the message [draft] [at] another time, which is [shown] so. */
    fun reschedule(draft: ULong, at: Instant, shown: String) = attempt {
        mail.reschedule(draft, at)
        say(Words.Own(R.string.scheduled_for, Words.Said(shown)))
    }

    fun deleteScheduled(draft: ULong) = attempt {
        mail.deleteScheduled(draft)
        say(Words.Own(R.string.message_deleted))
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

    fun say(words: Words) = say(Notice(words))

    /** Says [notice] in place of the last, unless that waits to be read or, for the news of a message, can still undo something else. */
    fun say(notice: Notice) = _uiState.update {
        val shown = it.notice
        val stays = when {
            shown == null || notice.interrupts -> false
            shown.interrupts && isWriting -> true
            else -> notice.newsOf != null && notice.newsOf != shown.draft && shown.canUndo(Instant.now())
        }
        if (stays) it else it.copy(notice = notice)
    }

    /** [notice] was heard. After it, the newest message that can still be undone says so again. */
    fun heard(notice: Notice) = _uiState.update { if (it.notice === notice) it.copy(notice = undoable()) else it }

    private fun undoable(): Notice? {
        if (isWriting) return null
        val (draft, leaves) = mail.sending.value.maxByOrNull { it.value } ?: return null
        return if (leaves > Instant.now()) sending(draft, leaves) else null
    }

    /** What was said ends where a message is written, unless it has to be answered, and what can be undone says so again after it. */
    fun isWriting(isWriting: Boolean) {
        if (isWriting == this.isWriting) return
        this.isWriting = isWriting
        _uiState.update { it.copy(notice = if (isWriting) it.notice?.takeIf(Notice::interrupts) else it.notice ?: undoable()) }
    }

    private fun attempt(work: suspend () -> Unit) = attempt({ say(Notice(it.words)) }, work)
}
