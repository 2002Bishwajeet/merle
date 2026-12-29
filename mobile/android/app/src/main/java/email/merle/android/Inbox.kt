package email.merle.android

import android.app.Application
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import email.merle.core.FolderRole
import email.merle.core.MailStore
import email.merle.core.ThreadSummary
import java.io.File
import kotlin.math.abs
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

const val PAGE_SIZE = 50
private const val KEPT_PAGES = 6

sealed interface InboxState {
    data object Opening : InboxState

    data class Failed(val reason: String) : InboxState

    /** The id of every conversation, and the rows near the ones on screen. */
    data class Ready(val ids: List<ULong>, val pages: Map<Int, Map<ULong, ThreadSummary>> = emptyMap()) : InboxState {
        fun row(index: Int): ThreadSummary? = pages[index / PAGE_SIZE]?.get(ids[index])

        /** With [page] loaded, and without the pages furthest from it. */
        fun with(page: Int, rows: List<ThreadSummary>): Ready {
            val all = pages + (page to rows.associateBy(ThreadSummary::id))
            val near = all.keys.sortedBy { abs(it - page) }.take(KEPT_PAGES).toSet()
            return copy(pages = all.filterKeys(near::contains))
        }
    }
}

class Inbox(application: Application) : AndroidViewModel(application) {
    private val states = MutableStateFlow<InboxState>(InboxState.Opening)
    val state: StateFlow<InboxState> = states.asStateFlow()
    private val loading = mutableSetOf<Int>()
    private var store: MailStore? = null
    private var folder: ULong? = null

    init {
        attempt {
            val directory = File(application.noBackupFilesDir, "mail").apply { mkdirs() }
            val (opened, inbox, ids) = withContext(Dispatchers.IO) {
                val store = MailStore.open(File(directory, "mail.db").path, StoreKey(File(directory, "key")).load())
                addSampleMail(store)
                val inbox = store.folders().firstOrNull { it.role == FolderRole.INBOX }?.id
                Triple(store, inbox, inbox?.let(store::threadIds).orEmpty())
            }
            store = opened
            folder = inbox
            states.value = InboxState.Ready(ids)
        }
    }

    /** Loads the page of the row at [index]. */
    fun show(index: Int) {
        val ready = states.value as? InboxState.Ready ?: return
        val (store, folder) = (store ?: return) to (folder ?: return)
        val page = index / PAGE_SIZE
        if (page in ready.pages || !loading.add(page)) return
        attempt {
            try {
                val first = page * PAGE_SIZE
                val wanted = ready.ids.subList(first, minOf(first + PAGE_SIZE, ready.ids.size))
                val rows = withContext(Dispatchers.IO) { store.threads(folder, wanted) }
                states.update { (it as? InboxState.Ready)?.with(page, rows) ?: it }
            } finally {
                loading.remove(page)
            }
        }
    }

    private fun attempt(work: suspend () -> Unit) {
        viewModelScope.launch {
            try {
                work()
            } catch (stopped: CancellationException) {
                throw stopped
            } catch (error: Exception) {
                states.value = InboxState.Failed(error.message ?: error.toString())
            }
        }
    }

    override fun onCleared() {
        store?.close()
    }
}
