package email.merle.android.search

import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.foundation.text.input.clearText
import androidx.compose.foundation.text.input.setTextAndPlaceCursorAtEnd
import androidx.compose.runtime.snapshotFlow
import androidx.lifecycle.SavedStateHandle
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import email.merle.android.R
import email.merle.android.data.MailRepository
import email.merle.android.data.Words
import email.merle.android.data.attempt
import email.merle.android.data.words
import email.merle.android.list.PAGE
import email.merle.core.FoundEmail
import email.merle.core.MailSearch
import email.merle.core.MailStore
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Job
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

private const val TEXT = "text"
private const val EVERYWHERE = "everywhere"

/** How long the typing rests before the phone is searched, and how much longer before a server, as each time signs in to it anew. */
private const val BETWEEN_LETTERS = 200L
private const val BEFORE_SERVERS = 600L
private const val BETWEEN_READS = 300L

/** The most rows a search gives at once. */
private const val MOST_ROWS = 200

/** Searching the mail, opened over [folder]. What a search found stays on screen until the next one takes its place. */
class SearchViewModel(private val mail: MailRepository, private val folder: ULong?, private val saved: SavedStateHandle) : ViewModel() {
    private val _uiState = MutableStateFlow(SearchUiState(isEverywhere = saved[EVERYWHERE] ?: true))
    val uiState: StateFlow<SearchUiState> = _uiState.asStateFlow()

    val typed = TextFieldState(saved[TEXT] ?: "")

    /** The search on screen, and the one to take its place. */
    private var running: Running? = null
    private var next: Job? = null

    /** What Search was pressed for before it was searched for. */
    private var meant: String? = null

    init {
        attempt {
            val folders = mail.read(MailStore::folders)
            _uiState.update { it.copy(folders = folders, folder = folders.firstOrNull { it.id == folder }) }
        }
        attempt { readRecent() }
        viewModelScope.launch {
            val wanted = combine(snapshotFlow { typed.text.toString() }, uiState.map { it.isEverywhere }, ::Pair).distinctUntilChanged()
            wanted.collectLatest { (text, isEverywhere) ->
                saved[TEXT] = text
                if (text.isNotBlank()) delay(BETWEEN_LETTERS)
                look(text, isEverywhere)
            }
        }
    }

    private suspend fun readRecent() {
        val recent = mail.read(MailStore::recentSearches)
        _uiState.update { it.copy(recent = recent) }
    }

    private fun look(text: String, isEverywhere: Boolean) {
        next?.cancel()
        if (text.isBlank()) return replace(null, null)
        next = attempt {
            val isSearch = mail.search(text, folder.takeIf { !isEverywhere }) { search -> Running(search, text, this).begin(isEverywhere) }
            if (!isSearch) replace(null, null)
        }
    }

    /** Puts what [run] has [found] on screen, and stops the search that was there. */
    private fun replace(run: Running?, found: Found?) {
        running?.scope?.cancel()
        running = run
        next = null
        _uiState.update { it.copy(found = found) }
        if (run != null && run.text == meant) run.remember()
        meant = null
    }

    fun on(action: SearchAction) {
        when (action) {
            SearchAction.Submit -> submit()
            SearchAction.Clear -> typed.clearText()
            is SearchAction.Choose -> {
                saved[EVERYWHERE] = action.isEverywhere
                _uiState.update { it.copy(isEverywhere = action.isEverywhere) }
            }
            is SearchAction.Repeat -> {
                typed.setTextAndPlaceCursorAtEnd(action.text)
                submit()
            }
            is SearchAction.Forget -> forget { it.forgetSearch(action.text) }
            SearchAction.ForgetAll -> forget(MailStore::forgetSearches)
            is SearchAction.Show -> running?.show(action.position)
            SearchAction.AskMore -> running?.askMore()
            SearchAction.AskAgain -> running?.askAgain()
            is SearchAction.Open -> if (action.email.opens == null) mail.tell(Words.Own(R.string.opens_later)) else running?.remember()
            SearchAction.Back -> Unit
        }
    }

    private fun submit() {
        val text = typed.text.toString()
        val run = running
        if (run?.text == text) run.remember() else meant = text
    }

    private fun forget(work: (MailStore) -> Unit) = attempt {
        mail.read(work)
        readRecent()
    }

    private fun attempt(work: suspend () -> Unit) = attempt({ mail.tell(it.words) }, work)

    /** The [search] for [text], and the scope of every call on it. It ends with that. */
    private inner class Running(private val search: MailSearch, val text: String, val scope: CoroutineScope) {
        /** Held while the search is read, so that what was read before never comes after. */
        private val reading = Mutex()

        suspend fun begin(isEverywhere: Boolean) {
            scope.launch(start = CoroutineStart.UNDISPATCHED) {
                mail.changed.collect {
                    attempt { readAgain() }.join()
                    delay(BETWEEN_READS)
                }
            }
            val found = reading.withLock {
                val found = mail.read {
                    val results = search.results()
                    val page = results.ids.take(PAGE)
                    Found(text, isEverywhere, results.ids, results.ids.size, results.anyWord, results.unfinished, results.unfinished.toSet()).with(page, search.rows(page))
                }
                found.also { replace(this, it) }
            }
            delay(BEFORE_SERVERS)
            ask(found.unfinished)
        }

        /** Loads the rows around the one at [position]. */
        fun show(position: Int) = attempt {
            reading.withLock {
                val wanted = found?.run { pageAt(position).filter { it !in rows } }.orEmpty()
                if (wanted.isEmpty()) return@withLock
                val rows = mail.read { search.rows(wanted) }
                change { it.with(wanted, rows, position) }
            }
        }

        /** Reads the rows held again: one that only a server had may open now, or have left the folder. */
        private suspend fun readAgain() = reading.withLock {
            val held = found?.run { rows.keys + gone }.orEmpty()
            val rows = mail.read { held.chunked(MOST_ROWS).flatMap(search::rows) }
            change { it.with(held, rows) }
        }

        fun askMore() {
            found?.run { ask(unfinished - asking - refusals.keys) }
        }

        fun askAgain() {
            found?.run { ask(refusals.keys) }
        }

        /** Asks the servers of [accounts], each by itself: one may take minutes. */
        private fun ask(accounts: Collection<ULong>) {
            if (accounts.isEmpty()) return
            change { it.copy(asking = it.asking + accounts, refusals = it.refusals - accounts.toSet()) }
            for (account in accounts) attempt {
                var refusal = emptyMap<ULong, Words>()
                scope.attempt({ refusal = mapOf(account to it.words) }) { mail.askServer(search, account) }.join()
                reading.withLock {
                    val now = mail.read { search.results() }
                    change { it.copy(ids = now.ids, unfinished = now.unfinished, asking = it.asking - account, refusals = it.refusals + refusal) }
                }
            }
        }

        fun remember() = attempt {
            mail.read { search.remember() }
            readRecent()
        }

        private val found get() = uiState.value.found

        private fun change(change: (Found) -> Found) = _uiState.update { it.copy(found = it.found?.let(change)) }

        private fun attempt(work: suspend () -> Unit) = scope.attempt({ mail.tell(it.words) }, work)
    }
}
