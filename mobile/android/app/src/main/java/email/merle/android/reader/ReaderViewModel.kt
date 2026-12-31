package email.merle.android.reader

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import email.merle.android.R
import email.merle.android.data.MailRepository
import email.merle.android.data.Words
import email.merle.android.data.attempt
import email.merle.android.data.words
import email.merle.android.list.destinations
import email.merle.core.Body
import email.merle.core.InvitationAnswer
import email.merle.core.KeyDecision
import email.merle.core.MessageSummary
import email.merle.core.OpenedMessage
import email.merle.core.SenderKey
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/** A conversation being read, in the folder it was opened from, and at the email [found] where a search found one. */
class ReaderViewModel(private val mail: MailRepository, val folder: ULong, val thread: ULong, found: ULong? = null) : ViewModel() {
    private val _uiState = MutableStateFlow(ReaderUiState(isFound = found != null))
    val uiState: StateFlow<ReaderUiState> = _uiState.asStateFlow()
    val files = AttachedFiles(mail, viewModelScope, _uiState, ::openAgain)

    /** Opens the emails the conversation opens with. Those on this phone show at once, before the rest is fetched. */
    init {
        attempt {
            val (folders, tabs, conversation) = mail.read { store -> Triple(store.folders(), store.tabs(), store.conversation(folder, thread)) }
            val its = folders.firstOrNull { it.id == folder }
            val elsewhere = destinations(listOfNotNull(its), folders, tabs)
            val tab = if (elsewhere.tabs.isEmpty()) null else mail.read { it.tabOf(folder, thread) }
            // What is above the one found stays folded, which leaves that one near the top.
            val first = conversation.messages.indexOfFirst { it.id == found }
            val messages = conversation.messages.filterIndexed { position, message -> message.id == found || (position > first && message.id in conversation.opens) }
            for (message in messages) keep(mail.openMessage(message.id, false))
            _uiState.update { it.copy(folder = its, conversation = conversation, elsewhere = elsewhere, tab = tab) }
            val folded = _uiState.value.newestHere?.takeIf { it !in messages }?.let { mail.openMessage(it.id, false) }
            _uiState.update { it.copy(foldedHere = folded) }
            markRead(messages)
            for (message in messages) fetch(message)
        }
    }

    fun open(message: MessageSummary) = attempt {
        show(message)
        fetch(message)
    }

    /** Opens what is on this phone of [message], which is read once its text is here. */
    private suspend fun show(message: MessageSummary) {
        keep(mail.openMessage(message.id, false))
        markRead(listOf(message))
    }

    private suspend fun markRead(messages: List<MessageSummary>) {
        val opened = _uiState.value.opened
        val read = messages.filter { it.unread && opened[it.id]?.body !is Body.NotDownloaded }
        if (read.isNotEmpty()) mail.change { store -> for (message in read) store.markRead(message.folder, message.id, true) }
    }

    private suspend fun fetch(message: MessageSummary) {
        val state = _uiState.value
        val account = state.folder?.account ?: return
        if (state.opened[message.id]?.body !is Body.NotDownloaded || message.id in state.fetching) return
        _uiState.update { it.copy(fetching = it.fetching + message.id) }
        try {
            mail.download(message.id, account)
            show(message)
        } finally {
            _uiState.update { it.copy(fetching = it.fetching - message.id) }
        }
    }

    /** Tries again to get the text of an open email. */
    fun fetchAgain(id: ULong) = attempt { _uiState.value.conversation?.messages?.firstOrNull { it.id == id }?.let { fetch(it) } }

    /** Ends what is under way: a text that arrives after the reader was left hasn't been read. */
    fun leave() {
        viewModelScope.cancel()
        files.leave()
    }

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

    fun answerInvitation(message: OpenedMessage, answer: InvitationAnswer) = finish(message.id) {
        mail.answerInvitation(message.id, answer)
        openAgain(message.id)
    }

    fun unsubscribe(message: OpenedMessage) = finish(message.id) {
        mail.tell(Words.Own(R.string.unsubscribing))
        mail.tell(Words.Said(mail.unsubscribe(message.id)))
    }

    /** Does [work] for [message] once at a time, to its end though the reader is left, and tells what went wrong over whichever screen is there. */
    private fun finish(message: ULong, work: suspend () -> Unit) {
        if (message in _uiState.value.answering) return
        _uiState.update { it.copy(answering = it.answering + message) }
        viewModelScope.launch {
            withContext(NonCancellable) {
                try {
                    work()
                } catch (error: Exception) {
                    mail.tell(error.words)
                } finally {
                    _uiState.update { it.copy(answering = it.answering - message) }
                }
            }
        }
    }

    private suspend fun reopen() {
        for (message in _uiState.value.opened.keys) openAgain(message)
    }

    private suspend fun openAgain(message: ULong) = keep(mail.openMessage(message, _uiState.value.opened[message]?.images?.areLoaded == true))

    private fun keep(message: OpenedMessage) = _uiState.update { it.copy(opened = it.opened + (message.id to message)) }

    private fun attempt(work: suspend () -> Unit) {
        _uiState.update { it.copy(failure = null) }
        attempt({ error -> _uiState.update { it.copy(failure = error.words) } }, work)
    }
}
