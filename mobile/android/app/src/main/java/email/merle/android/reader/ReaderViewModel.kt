package email.merle.android.reader

import androidx.lifecycle.SavedStateHandle
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import androidx.navigation.toRoute
import email.merle.android.R
import email.merle.android.data.MailRepository
import email.merle.android.data.Words
import email.merle.android.data.words
import email.merle.android.navigation.ReaderRoute
import email.merle.core.Body
import email.merle.core.KeyDecision
import email.merle.core.MessageSummary
import email.merle.core.OpenedMessage
import email.merle.core.SenderKey
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

/** A conversation being read, in the folder it was opened from. */
class ReaderViewModel(private val mail: MailRepository, val folder: ULong, val thread: ULong) : ViewModel() {
    constructor(mail: MailRepository, saved: SavedStateHandle) : this(mail, saved.toRoute<ReaderRoute>())

    private constructor(mail: MailRepository, route: ReaderRoute) : this(mail, route.folder.toULong(), route.thread.toULong())

    private val _uiState = MutableStateFlow(ReaderUiState())
    val uiState: StateFlow<ReaderUiState> = _uiState.asStateFlow()

    /** Opens the emails the conversation opens with. Those on this phone show at once, before the rest is fetched. */
    init {
        attempt {
            val (its, conversation) = mail.read { store -> store.folders().firstOrNull { it.id == folder } to store.conversation(folder, thread) }
            val messages = conversation.messages.filter { it.id in conversation.opens }
            for (message in messages) show(message)
            _uiState.update { it.copy(folder = its, conversation = conversation) }
            for (message in messages) fetch(message)
        }
    }

    fun open(message: MessageSummary) = attempt {
        show(message)
        fetch(message)
    }

    /** Opens what is on this phone of [message], which is read once its text is here. */
    private suspend fun show(message: MessageSummary) {
        val shown = mail.openMessage(message.id, false)
        keep(shown)
        if (message.unread && shown.body !is Body.NotDownloaded) mail.change { it.markRead(message.folder, message.id, true) }
    }

    private suspend fun fetch(message: MessageSummary) {
        val state = _uiState.value
        val account = state.folder?.account ?: return
        if (state.opened[message.id]?.body !is Body.NotDownloaded || message.id in state.fetching) return
        _uiState.update { it.copy(fetching = it.fetching + message.id) }
        try {
            if (mail.download(message.id, account)) {
                show(message)
            } else {
                val email = mail.read { store -> store.accounts().firstOrNull { it.id == account }?.person?.email.orEmpty() }
                _uiState.update { it.copy(failure = Words.Own(R.string.password_gone, Words.Said(email))) }
            }
        } finally {
            _uiState.update { it.copy(fetching = it.fetching - message.id) }
        }
    }

    /** Tries again to get the text of an open email. */
    fun fetchAgain(id: ULong) = attempt { _uiState.value.conversation?.messages?.firstOrNull { it.id == id }?.let { fetch(it) } }

    /** Ends what is under way: a text that arrives after the reader was left hasn't been read. */
    fun leave() = viewModelScope.cancel()

    fun showAll() = _uiState.update { it.copy(showsAll = true) }

    fun loadImages(message: OpenedMessage) = attempt { keep(mail.openMessage(message.id, true)) }

    fun alwaysLoadImages(message: OpenedMessage) = attempt {
        mail.read { it.alwaysLoadImages(message.sender.email, true) }
        reopen()
    }

    /** Records the decision and reads every open email again, as it changes what their signatures are worth. */
    fun decide(key: SenderKey, decision: KeyDecision) = attempt {
        try {
            mail.change { it.decideKey(key.email, key.fingerprint, decision) }
        } finally {
            reopen()
        }
    }

    fun star() = attempt {
        val starred = _uiState.value.conversation?.starred ?: return@attempt
        mail.change { it.setStarred(folder, thread, !starred) }
        _uiState.update { it.copy(conversation = it.conversation?.copy(starred = !starred)) }
    }

    private suspend fun reopen() {
        for (message in _uiState.value.opened.values) keep(mail.openMessage(message.id, message.images.areLoaded))
    }

    private fun keep(message: OpenedMessage) = _uiState.update { it.copy(opened = it.opened + (message.id to message)) }

    private fun attempt(work: suspend () -> Unit) {
        viewModelScope.launch {
            _uiState.update { it.copy(failure = null) }
            try {
                work()
            } catch (stopped: CancellationException) {
                throw stopped
            } catch (error: Exception) {
                _uiState.update { it.copy(failure = error.words) }
            }
        }
    }
}
