package email.merle.android.compose

import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.foundation.text.input.clearText
import androidx.compose.foundation.text.input.setTextAndPlaceCursorAtEnd
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.lifecycle.SavedStateHandle
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import email.merle.android.R
import email.merle.android.compose.ComposeUiState.Ending
import email.merle.android.data.MailRepository
import email.merle.android.data.Words
import email.merle.android.data.attempt
import email.merle.android.data.words
import email.merle.core.DraftFields
import email.merle.core.MailException
import email.merle.core.Person
import email.merle.core.RichText
import email.merle.core.Writing
import email.merle.core.typedPeople
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.conflate
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.drop
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

private const val DRAFT = "draft"
private const val BETWEEN_KEEPS = 300L

/**
 * A message being written, which [begin] opens. What is typed is kept on the phone a few times a second, and the
 * screen comes back to it after the system ended the app.
 */
class ComposeViewModel(
    private val mail: MailRepository,
    private val saved: SavedStateHandle,
    refusal: String? = null,
    private val begin: suspend () -> Writing,
) : ViewModel() {
    private val _uiState = MutableStateFlow(ComposeUiState(failure = refusal?.let(Words::Said)))
    val uiState: StateFlow<ComposeUiState> = _uiState.asStateFlow()

    /** What is typed in each address field and isn't a person yet. */
    val typed = Recipients.entries.associateWith { TextFieldState() }
    val subject = TextFieldState()

    /** Its text, which comes with the draft. */
    var letter by mutableStateOf(Letter(RichText("", emptyList())))
        private set

    private lateinit var writing: Writing
    private val keeping = Mutex()
    private var kept: DraftFields? = null

    init {
        attempt({ error -> _uiState.update { it.copy(ending = Ending.NotOpened(error.words)) } }) { open() }
    }

    private suspend fun open() {
        writing = saved.get<Long>(DRAFT)?.let { written(it.toULong()) } ?: begin()
        val (draft, state) = mail.read { writing.draft() to writing.state() }
        val fields = draft.fields
        letter = Letter(fields.body)
        subject.setTextAndPlaceCursorAtEnd(fields.subject)
        kept = fields
        saved[DRAFT] = draft.id.toLong()
        _uiState.update {
            it.copy(
                draft = draft,
                people = mapOf(Recipients.To to fields.to, Recipients.Cc to fields.cc, Recipients.Bcc to fields.bcc),
                files = draft.files,
                state = state,
            )
        }
        for (field in Recipients.entries) {
            viewModelScope.launch { snapshotFlow { typed.getValue(field).text.toString() }.drop(1).collectLatest { look(field, it) } }
        }
        val texts = snapshotFlow { listOf(subject.text.toString(), letter.body) + typed.values.map { it.text.toString() } }
        combine(texts, _uiState.map { it.people }.distinctUntilChanged()) { _, _ -> }.conflate().collect {
            keep()
            delay(BETWEEN_KEEPS)
        }
    }

    /** The message that was being written when the system ended the app; null when nothing had been written in it. */
    private suspend fun written(id: ULong) = try {
        mail.read { it.openDraft(id) }
    } catch (_: MailException.Gone) {
        null
    }

    /** Keeps the message as it is now, and before the app may end. */
    fun keepNow() = viewModelScope.launch { keep() }

    /** Keeps the message as it is now; false when it can't be. */
    private suspend fun keep(): Boolean = keeping.withLock {
        if (_uiState.value.draft == null || _uiState.value.ending != null) return@withLock true
        letter.catchUp()
        val fields = fields()
        if (fields == kept) return@withLock true
        try {
            val state = mail.read { writing.change(fields) }
            kept = fields
            _uiState.update { it.copy(state = state, failure = null) }
            true
        } catch (stopped: CancellationException) {
            throw stopped
        } catch (error: Exception) {
            _uiState.update { it.copy(failure = error.words) }
            false
        }
    }

    private fun fields(): DraftFields {
        // Whoever is still being typed goes along: the message may be closed in the middle of an address.
        val everyone = { field: Recipients -> _uiState.value.people[field].orEmpty() + typedPeople(typed.getValue(field).text.toString(), true).people }
        return DraftFields(everyone(Recipients.To), everyone(Recipients.Cc), everyone(Recipients.Bcc), subject.text.toString(), letter.body)
    }

    /** Takes in what was typed in [field], and looks up who it may be the start of. */
    private suspend fun look(field: Recipients, text: String) {
        val found = typedPeople(text, false)
        val start = found.rest.trim()
        if (found.people.isNotEmpty()) {
            add(field, found.people)
            // This is typed anew, and looked up then.
            return typed.getValue(field).setTextAndPlaceCursorAtEnd(start)
        }
        val those = if (start.isEmpty()) emptyList() else try {
            mail.read { writing.suggest(start) }
        } catch (_: MailException) {
            emptyList()
        }
        _uiState.update { it.copy(suggestions = those) }
    }

    private fun add(field: Recipients, those: List<Person>) = _uiState.update {
        it.copy(people = it.people + (field to (it.people[field].orEmpty() + those).distinct()), suggestions = emptyList())
    }

    fun on(action: ComposeAction) {
        when (action) {
            is ComposeAction.Add -> {
                typed.getValue(action.to).clearText()
                add(action.to, listOf(action.person))
            }
            is ComposeAction.Remove -> _uiState.update { it.copy(people = it.people + (action.from to it.people[action.from].orEmpty() - action.person)) }
            is ComposeAction.Leave -> leave(action.field)
            is ComposeAction.Attach -> attempt {
                for (file in action.files) {
                    val (attached, state) = mail.attach(writing, file).let { it to mail.read { writing.state() } }
                    _uiState.update { it.copy(files = it.files + attached, state = state) }
                }
            }
            is ComposeAction.Detach -> attempt {
                val state = mail.read { writing.detach(action.file.id) }
                _uiState.update { it.copy(files = it.files - action.file, state = state) }
            }
            is ComposeAction.Encrypt -> attempt {
                val state = mail.read { writing.setEncrypted(action.isOn) }
                _uiState.update { it.copy(state = state) }
            }
            is ComposeAction.Send -> send(action.asItIs)
            ComposeAction.DontSend -> _uiState.update { it.copy(asks = false) }
            ComposeAction.Close -> {
                // Nothing is there yet to leave in Drafts.
                if (_uiState.value.draft == null) return _uiState.update { it.copy(ending = Ending.Gone) }
                attempt {
                    keep()
                    end { if (it.putAway()) Ending.InDrafts else Ending.Gone }
                }
            }
            ComposeAction.Discard -> attempt { end { it.discard(); Ending.Gone } }
            is ComposeAction.Tell -> _uiState.update { it.copy(problem = action.problem) }
            ComposeAction.Told -> _uiState.update { it.copy(problem = null) }
        }
    }

    /** Makes people of what is typed in [field]. */
    private fun leave(field: Recipients) {
        val text = typed.getValue(field)
        val those = typedPeople(text.text.toString(), true).people
        text.clearText()
        add(field, those)
    }

    /** Hands the message over to be sent, unless something stops it or has to be asked first. */
    private fun send(asItIs: Boolean) = attempt {
        _uiState.update { it.copy(asks = false) }
        Recipients.entries.filter { typed.getValue(it).text.isNotEmpty() }.forEach(::leave)
        if (!keep()) return@attempt
        val state = mail.read { writing.state() }
        val problem = state.problem
        when {
            problem != null -> _uiState.update { it.copy(problem = Words.Said(problem)) }
            !asItIs && state.questions.isNotEmpty() -> _uiState.update { it.copy(asks = true) }
            else -> end {
                it.send()
                // Before the sync hears of it: its "Sent" comes after this.
                mail.tell(Words.Own(R.string.sending))
                Ending.Sent
            }
        }
    }

    /** Ends the writing with [work], which leaves the running sync something to send or save. */
    private suspend fun end(work: (Writing) -> Ending) {
        val ending = keeping.withLock { mail.change { work(writing) } }
        saved.remove<Long>(DRAFT)
        _uiState.update { it.copy(ending = ending) }
    }

    private fun attempt(work: suspend () -> Unit) = attempt({ error -> _uiState.update { it.copy(problem = error.words) } }, work)
}
