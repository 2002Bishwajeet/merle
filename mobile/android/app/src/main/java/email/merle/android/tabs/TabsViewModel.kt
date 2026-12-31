package email.merle.android.tabs

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import email.merle.android.R
import email.merle.android.data.MailRepository
import email.merle.android.data.Words
import email.merle.android.data.attempt
import email.merle.android.data.words
import email.merle.android.design.counted
import email.merle.core.MailStore
import email.merle.core.TabSettings
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.receiveAsFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

/** The Inbox's tabs, as they can be changed. */
class TabsViewModel(private val mail: MailRepository) : ViewModel() {
    private val _uiState = MutableStateFlow(TabsUiState())
    val uiState: StateFlow<TabsUiState> = _uiState.asStateFlow()

    private val places = Channel<Words>(Channel.BUFFERED)

    /** "Choir, 2 of 6", for TalkBack to say once a tab was moved. */
    val moved: Flow<Words> = places.receiveAsFlow()

    /** One read after the other: an older one never replaces a newer. */
    private val loading = Mutex()

    /** Changes under way: what was read before them is old. */
    private var changing = 0

    init {
        attempt { load() }
        viewModelScope.launch { mail.changed.collect { attempt { load() } } }
    }

    private suspend fun load() = loading.withLock {
        val tabs = mail.read(MailStore::tabSettings)
        if (changing == 0) _uiState.update { it.copy(tabs = tabs) }
    }

    /** Makes a tab called [name] and gives its id. */
    suspend fun add(name: String): String = mail.change { it.addTab(name) }

    fun hide(tab: TabSettings, isHidden: Boolean) {
        _uiState.update { now -> now.copy(tabs = now.tabs.map { if (it.id == tab.id) it.copy(hidden = isHidden) else it }) }
        change { mail.change { it.hideTab(tab.id, isHidden) } }
    }

    /** Moves [tab] to [place], counted from Primary's 0. */
    fun move(tab: String, place: Int) {
        val before = _uiState.value
        val after = before.moved(tab, place)
        val now = after.placeOf(tab)
        if (after == before) return
        _uiState.value = after
        change {
            mail.change { it.moveTab(tab, now.toUInt()) }
            places.send(Words.Own(R.string.place_of, Words.Said(after.tabs[now].name), Words.Said((now + 1).counted), Words.Said(after.tabs.size.counted)))
        }
    }

    private fun change(work: suspend () -> Unit) = attempt {
        changing++
        try {
            work()
        } finally {
            // What is being read is from before.
            loading.withLock { changing-- }
            load()
        }
    }

    private fun attempt(work: suspend () -> Unit) = attempt({ mail.tell(it.words) }, work)
}
