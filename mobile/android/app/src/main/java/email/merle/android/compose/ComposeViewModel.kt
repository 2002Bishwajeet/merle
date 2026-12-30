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
import email.merle.android.compose.ComposeUiState.Ending
import email.merle.android.data.MailRepository
import email.merle.android.data.PickedFile
import email.merle.android.data.Words
import email.merle.android.data.attempt
import email.merle.android.data.words
import email.merle.core.DraftFields
import email.merle.core.DraftState
import email.merle.core.MailException
import email.merle.core.Person
import email.merle.core.RichText
import email.merle.core.Writing
import email.merle.core.typedPeople
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.conflate
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.drop
import kotlinx.coroutines.flow.first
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
    private val begin: suspend () -> Writing,
) : ViewModel() {
    private val _uiState = MutableStateFlow(ComposeUiState())
    val uiState: StateFlow<ComposeUiState> = _uiState.asStateFlow()

    /** What is typed in each address field and isn't a person yet. */
    val typed = Recipients.entries.associateWith { TextFieldState() }
    val subject = TextFieldState()

    /** Its text, which comes with the draft. */
    var letter by mutableStateOf(Letter(RichText("", emptyList())))
        private set

    private lateinit var writing: Writing

    /** Held by what changes or ends the message, one at a time: a state read before another never comes after it. */
    private val keeping = Mutex()
    private var kept: DraftFields? = null

    /** The field and the text in it that the suggestions are for. */
    private var lookedUp: Pair<Recipients, String>? = null

    /** Held while files are copied, one after the other. */
    private val copying = Mutex()

    /** How many files couldn't be attached. */
    private var unattached = 0
    private var sending: Job? = null

    init {
        attempt({ error -> endAs(Ending.NotOpened(error.words)) }) { open() }
    }

    private suspend fun open() {
        writing = saved.get<Long>(DRAFT)?.let { written(it.toULong()) } ?: begin()
        val (draft, state) = mail.read { writing.draft() to writing.state() }
        val fields = draft.fields
        letter = Letter(fields.body)
        subject.setTextAndPlaceCursorAtEnd(fields.subject)
        kept = fields
        saved[DRAFT] = draft.id.toLong()
        val refusal = mail.forget(draft.id)
        _uiState.update {
            it.copy(
                draft = draft,
                people = mapOf(Recipients.To to fields.to, Recipients.Cc to fields.cc, Recipients.Bcc to fields.bcc),
                state = state,
                failure = refusal?.let(Words::Said),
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
        mail.openDraft(id)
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

    /** Shows how the message stands once [change] was made to it. */
    private suspend fun stand(change: (Writing) -> DraftState) = keeping.withLock {
        val state = mail.read { change(writing) }
        _uiState.update { it.copy(state = state) }
    }

    /** Whoever is still being typed goes along: the message may be closed in the middle of an address. */
    private fun fields() = DraftFields(everyone(Recipients.To), everyone(Recipients.Cc), everyone(Recipients.Bcc), subject.text.toString(), letter.body)

    /** Who is in [field] once what is typed there is finished. */
    private fun everyone(field: Recipients) = typedPeople(there(field), typed.getValue(field).text.toString(), true).people

    private fun there(field: Recipients) = _uiState.value.people[field].orEmpty()

    /** Takes in what was typed in [field], and looks up who it may be the start of. */
    private suspend fun look(field: Recipients, text: String) {
        val found = typedPeople(there(field), text, false)
        if (found.rest != text.trim()) {
            put(field, found.people)
            // This is typed anew, and looked up then.
            return typed.getValue(field).setTextAndPlaceCursorAtEnd(found.rest)
        }
        val those = if (found.rest.isEmpty()) emptyList() else try {
            mail.read { writing.suggest(found.rest) }
        } catch (_: MailException) {
            emptyList()
        }
        lookedUp = field to text
        _uiState.update { it.copy(suggestions = those, isWhole = found.whole) }
    }

    private fun put(field: Recipients, people: List<Person>) = _uiState.update { it.copy(people = it.people + (field to people), suggestions = emptyList()) }

    fun on(action: ComposeAction) {
        when (action) {
            is ComposeAction.Add -> add(action.person, action.to)
            is ComposeAction.Remove -> _uiState.update { it.copy(people = it.people + (action.from to it.people[action.from].orEmpty() - action.person)) }
            is ComposeAction.Leave -> leave(action.field)
            is ComposeAction.Enter -> enter(action.field)
            is ComposeAction.Attach -> attach(action.files)
            is ComposeAction.Detach -> attempt { stand { it.detach(action.file.id) } }
            is ComposeAction.Encrypt -> attempt { stand { it.setEncrypted(action.isOn) } }
            is ComposeAction.Send -> send(action.asItIs)
            ComposeAction.DontSend -> _uiState.update { it.copy(asks = false) }
            ComposeAction.Close -> close()
            ComposeAction.Discard -> attempt { end { mail.change { writing.discard() }; Ending.Gone } }
            is ComposeAction.Tell -> mail.tell(action.problem)
        }
    }

    private fun add(person: Person, field: Recipients) {
        typed.getValue(field).clearText()
        // Whoever was typed a moment ago may still be suggested.
        put(field, (there(field) + person).distinctBy { it.email.lowercase() })
    }

    /** Makes people of what is typed in [field]. */
    private fun leave(field: Recipients) {
        val everyone = everyone(field)
        typed.getValue(field).clearText()
        put(field, everyone)
    }

    /** Takes the first suggestion for what is typed in [field], and without one, or where it is an address already, what was typed. */
    private fun enter(field: Recipients) {
        val state = _uiState.value
        val first = state.suggestions.firstOrNull()
        val isFor = lookedUp == field to typed.getValue(field).text.toString()
        if (first != null && isFor && !state.isWhole) add(first.person, field) else leave(field)
    }

    private fun attach(files: List<PickedFile>) {
        _uiState.update { it.copy(attaching = it.attaching + files.size) }
        viewModelScope.launch {
            copying.withLock {
                for (file in files) {
                    val failed = { error: Exception ->
                        unattached++
                        // The message ended meanwhile.
                        if (error !is MailException.Gone) mail.tell(error.words)
                    }
                    attempt(failed) {
                        mail.attach(writing, file)
                        stand(Writing::state)
                    }.join()
                    _uiState.update { it.copy(attaching = it.attaching - 1) }
                }
            }
        }
    }

    /** Waits until every file picked so far is attached; false when one of them couldn't be. */
    private suspend fun attached(): Boolean {
        val before = unattached
        _uiState.first { it.attaching == 0 }
        return unattached == before
    }

    /** Hands the message over to be sent, unless something stops it or has to be asked first. */
    private fun send(asItIs: Boolean) {
        if (sending?.isActive == true) return
        sending = attempt {
            _uiState.update { it.copy(asks = false) }
            Recipients.entries.filter { typed.getValue(it).text.isNotEmpty() }.forEach(::leave)
            if (!attached() || !keep()) return@attempt
            val state = _uiState.value.state
            val problem = state?.problem
            when {
                problem != null -> mail.tell(Words.Said(problem))
                !asItIs && state?.question != null -> _uiState.update { it.copy(asks = true) }
                else -> end { mail.send(writing); Ending.Sent }
            }
        }
    }

    private fun close() {
        // Nothing is there yet to leave in Drafts.
        if (_uiState.value.draft == null) return endAs(Ending.Gone)
        val sent = sending
        attempt {
            // Send was tapped first.
            sent?.join()
            attached()
            keep()
            end { if (mail.change { writing.putAway() }) Ending.InDrafts else Ending.Gone }
        }
    }

    /** Ends the writing with [work], which leaves the running sync something to send or save. It ends once. */
    private suspend fun end(work: suspend () -> Ending) = keeping.withLock {
        if (_uiState.value.ending != null) return@withLock
        val ending = work()
        saved.remove<Long>(DRAFT)
        endAs(ending)
    }

    private fun endAs(ending: Ending) = _uiState.update { if (it.ending == null) it.copy(ending = ending) else it }

    private fun attempt(work: suspend () -> Unit) = attempt({ error -> mail.tell(error.words) }, work)
}
