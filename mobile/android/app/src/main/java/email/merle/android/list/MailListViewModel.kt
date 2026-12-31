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
import email.merle.android.design.counted
import email.merle.core.Chosen
import email.merle.core.Folder
import email.merle.core.FolderRole
import email.merle.core.InboxTab
import email.merle.core.ListAction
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

private const val SCOPE = "scope"
private const val FOLDER = "folder"
private const val TAB = "tab"
private const val PLACE = "place"
private const val BETWEEN_READS = 300L
private const val CHECKING_SHOWS = 600L

/** How long something may take before it is said to be under way. */
private const val WORKING_SHOWS = 300L

/** The mailbox on screen, and what is filed out of it, from the list or from the reader over it. */
class MailListViewModel(private val mail: MailRepository, private val saved: SavedStateHandle) : ViewModel() {
    private val _uiState = MutableStateFlow(MailListUiState(place = Place.valueOf(saved[PLACE] ?: Place.MAIL.name)))
    val uiState: StateFlow<MailListUiState> = _uiState.asStateFlow()

    /** The messages that came back, to say so above the list. */
    val unsent: StateFlow<List<Unsent>> = mail.unsent

    private val refreshing = Mutex()
    private val loading = mutableSetOf<Chosen>()

    /** What was taken back last: a second tap on Undo can come before the first is through. */
    private var undone: Undoable? = null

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

    /** What is to be shown. Without a folder that is the Inbox of its account, or of every account. */
    private data class Wanted(val scope: ULong?, val folder: ULong?, val tab: String?, val place: String?)

    private val wanted get() = Wanted(saved.get<Long>(SCOPE)?.toULong(), saved.get<Long>(FOLDER)?.toULong(), saved[TAB], saved[PLACE])

    fun choose(folder: Folder) {
        saved[FOLDER] = folder.id.toLong()
        startOver { it.copy(folder = folder) }
    }

    fun choose(tab: InboxTab) {
        saved[TAB] = tab.id
        startOver { it.copy(tab = tab) }
    }

    /** Shows the Inbox of [account], or without one that of every account, at [tab]. */
    fun openInbox(account: ULong?, tab: String? = saved[TAB]) {
        saved[SCOPE] = account?.toLong()
        saved[FOLDER] = null
        saved[TAB] = tab
        startOver { now -> now.copy(scope = account, folder = now.inboxes(account).firstOrNull { account != null }, tab = now.tabs.firstOrNull { it.id == tab }) }
    }

    /** Shows what waits for its time in [place]. */
    fun open(place: Place) {
        saved[PLACE] = place.name
        _uiState.update { it.copy(place = place, selected = emptySet()) }
        attempt { refresh() }
    }

    private fun startOver(change: (MailListUiState) -> MailListUiState) {
        saved[PLACE] = Place.MAIL.name
        loading.clear()
        _uiState.update { change(it).copy(place = Place.MAIL, isRead = false, lines = emptyList(), rows = emptyMap(), selected = emptySet(), draftsHere = emptyList()) }
        attempt { refresh() }
    }

    /** Reads everything shown again: the mailboxes, the list and the rows held. Opens on the Inbox. */
    private suspend fun refresh(): Unit = refreshing.withLock {
        val wanted = wanted
        val held = _uiState.value.rows.keys
        val swipes = mail.swipes()
        val change = mail.read { store ->
            val accounts = store.accounts()
            val scope = accounts.singleOrNull()?.id ?: wanted.scope.takeIf { id -> accounts.any { it.id == id } }
            val folders = store.folders()
            val tabs = store.tabs()
            val scheduled = store.scheduled()
            val own = folders.filter { it.account == scope }
            val folder = folders.firstOrNull { it.id == wanted.folder } ?: own.firstOrNull { it.role == FolderRole.INBOX } ?: own.firstOrNull()
            val tab = tabs.firstOrNull { it.id == wanted.tab } ?: tabs.firstOrNull()
            val mailboxes = { now: MailListUiState -> now.copy(accounts = accounts, scope = scope, folders = folders, tabs = tabs, folder = folder, tab = tab, scheduled = scheduled, swipes = swipes) }
            // Until the first sync of an account it has no mailboxes.
            if (folder == null && (scope != null || folders.isEmpty())) return@read mailboxes
            val lines = linesOf(if (folder == null) store.allInboxes(tab?.id) else store.conversations(folder.id, tab?.id), ZoneId.systemDefault())
            val rows = store.rowsOf(held)
            val draftsHere = if (folder?.role == FolderRole.DRAFTS) store.draftsHere(folder.account) else emptyList()
            val snoozed = if (wanted.place == Place.SNOOZED.name) store.snoozed().filter { one -> scope == null || own.any { it.id == one.folder } } else emptyList();
            { now: MailListUiState ->
                // What a sync took away is let go of.
                val selected = if (now.isSelecting) now.selected intersect lines.threads.toSet() else now.selected
                mailboxes(now).copy(isRead = true, lines = lines, rows = now.rows - held + rows, selected = selected, draftsHere = draftsHere, snoozed = snoozed)
            }
        }
        // Another mailbox was chosen meanwhile, which reads its own.
        if (wanted == this.wanted) _uiState.update(change)
    }

    /** Loads the rows around the line at [position]. */
    fun show(position: Int) {
        val shown = wanted
        val state = _uiState.value
        val asked = state.pageAt(position).filter { it !in state.rows && it !in loading }
        if (asked.isEmpty()) return
        loading += asked
        attempt {
            try {
                val found = mail.read { it.rowsOf(asked) }
                if (shown == wanted) _uiState.update { it.with(found, position) }
            } finally {
                loading -= asked.toSet()
            }
        }
    }

    // Selecting ends with its last row, with leaving the mailbox or the tab, and once something was done.

    fun select(chosen: Chosen) = _uiState.update { if (it.isActing) it else it.copy(selected = it.selected + chosen) }

    fun toggle(chosen: Chosen) {
        if (chosen !in _uiState.value.selected) select(chosen) else _uiState.update { if (it.isActing) it else it.copy(selected = it.selected - chosen) }
    }

    fun selectAll() = _uiState.update { it.copy(selected = it.lines.threads.toSet()) }

    fun stopSelecting() = _uiState.update { it.copy(selected = emptySet()) }

    /** Does what a swipe or a button asks for, or first asks when or where to. */
    fun perform(action: RowAction, chosen: List<Chosen>) {
        val state = _uiState.value
        when (action) {
            RowAction.ARCHIVE -> act(ListAction.Archive, chosen)
            RowAction.DELETE -> act(ListAction.Trash, chosen)
            RowAction.READ -> act(ListAction.Read(state.hasUnread(chosen)), chosen)
            RowAction.STAR -> act(ListAction.Star(!state.areStarred(chosen)), chosen)
            RowAction.SNOOZE, RowAction.MOVE -> _uiState.update { it.copy(asked = Asked(action, chosen)) }
            RowAction.NOTHING -> Unit
        }
    }

    /** Does [action] with what was [Asked], or nothing after all. A sheet can be tapped again while it closes. */
    fun answer(action: ListAction?) {
        val asked = _uiState.value.asked ?: return
        _uiState.update { it.copy(asked = null) }
        if (action != null) act(action, asked.chosen)
    }

    /** Does [action] with [chosen], each in its own folder, as one change. Those it was done with are no longer selected. */
    fun act(action: ListAction, chosen: List<Chosen>) = doing(chosen, { working(it, action) }) { acting ->
        val change = mail.act(acting, action)
        val changed = mail.read { change.changed() }
        _uiState.update { it.copy(selected = it.selected - changed.toSet()) }
        _uiState.value.done(action, changed) to change
    }

    /** Brings [chosen] back now that was put off. */
    fun unsnooze(chosen: Chosen) {
        val folder = _uiState.value.nameOf(chosen.folder)
        doing(listOf(chosen), { Words.Own(R.string.moving_to, Words.Said(it.counted), folder) }) {
            Words.Own(R.string.back_in, folder) to mail.unsnooze(chosen.folder, chosen.thread)
        }
    }

    /** Does [work] with [chosen], but for those that something is being done with already, and says what came of it. */
    private fun doing(chosen: List<Chosen>, working: MailListUiState.(Int) -> Words, work: suspend (List<Chosen>) -> Pair<Words, Undoable>) {
        val state = _uiState.value
        val acting = chosen.filter { it !in state.acting }
        if (acting.isEmpty()) return
        _uiState.update { it.copy(acting = it.acting + acting) }
        attempt {
            try {
                val (done, change) = saying(state.working(acting.size)) { work(acting) }
                say(done, change)
                refresh()
            } finally {
                _uiState.update { it.copy(acting = it.acting - acting.toSet()) }
            }
        }
    }

    /** Deletes the tab with this [id], which is called [name]. */
    fun deleteTab(id: String, name: String) = attempt {
        say(Words.Own(R.string.tab_deleted, Words.Said(name)), mail.change { it.deleteTab(id) })
    }

    private suspend fun say(done: Words, change: Undoable) {
        val canUndo = mail.read { change.canUndo() }
        say(Notice(done, change.takeIf { canUndo }))
    }

    /** Takes [change] back, once. */
    fun undo(change: Undoable) {
        if (change === undone) return
        undone = change
        attempt { saying(Words.Own(R.string.undoing)) { mail.undo(change) } }
    }

    /** Does [work], and says [words] while it takes longer than a moment. */
    private suspend fun <T> saying(words: Words, work: suspend () -> T): T {
        val working = Notice(words, isWorking = true)
        val slow = viewModelScope.launch {
            delay(WORKING_SHOWS)
            say(working)
        }
        try {
            return work()
        } finally {
            slow.cancel()
            heard(working)
        }
    }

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

/** The rows of [chosen] that are there; the store reads those of a folder at a time. */
private fun MailStore.rowsOf(chosen: Collection<Chosen>): Map<Chosen, ThreadSummary> =
    chosen.groupBy(Chosen::folder).flatMap { (folder, its) -> threads(folder, its.map(Chosen::thread)).map { Chosen(folder, it.id) to it } }.toMap()
