package email.merle.android.reader

import android.app.Application
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.SavedStateHandle
import androidx.lifecycle.viewModelScope
import androidx.navigation.toRoute
import email.merle.android.MerleApplication
import email.merle.android.data.words
import email.merle.android.navigation.ReaderRoute
import email.merle.core.KeyDecision
import email.merle.core.MailStore
import email.merle.core.MessageSummary
import email.merle.core.OpenedMessage
import email.merle.core.SenderKey
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

/** A conversation being read. */
class ReaderViewModel(application: Application, saved: SavedStateHandle) : AndroidViewModel(application) {
    private val mail = (application as MerleApplication).mail
    private val folder = saved.toRoute<ReaderRoute>().folder.toULong()
    val thread = saved.toRoute<ReaderRoute>().thread.toULong()

    private val _uiState = MutableStateFlow(ReaderUiState())
    val uiState: StateFlow<ReaderUiState> = _uiState.asStateFlow()

    /** Opens the newest email and the newest unread ones, which are then read. */
    init {
        change { store ->
            val its = store.folders().firstOrNull { it.id == folder }
            val conversation = store.conversation(folder, thread)
            val opened = opensWith(conversation.messages).associate { it.id to store.read(it) }
            _uiState.update { it.copy(folder = its, conversation = conversation, opened = opened) }
        }
    }

    fun open(message: MessageSummary) = change { store -> show(store.read(message)) }

    fun showAll() = _uiState.update { it.copy(showsAll = true) }

    fun loadImages(message: OpenedMessage) = change { store -> show(store.openMessage(message.id, true)) }

    fun alwaysLoadImages(message: OpenedMessage) = change { store ->
        store.alwaysLoadImages(message.sender.email, true)
        reopen(store)
    }

    /** Records the decision and reads every open email again, as it changes what their signatures are worth. */
    fun decide(key: SenderKey, decision: KeyDecision) = change { store ->
        try {
            store.decideKey(key.email, key.fingerprint, decision)
        } finally {
            reopen(store)
        }
    }

    fun star() = change { store ->
        store.setStarred(folder, thread, _uiState.value.conversation?.starred != true)
        val conversation = store.conversation(folder, thread)
        _uiState.update { it.copy(conversation = conversation) }
    }

    private fun show(message: OpenedMessage) = _uiState.update { it.copy(opened = it.opened + (message.id to message)) }

    private fun reopen(store: MailStore) =
        _uiState.value.opened.values.forEach { message -> show(store.openMessage(message.id, message.images.areLoaded)) }

    /** Does [work] off the main thread, and shows why when it fails. */
    private fun change(work: (MailStore) -> Unit) {
        viewModelScope.launch {
            _uiState.update { it.copy(failure = null) }
            try {
                mail.change(thread, work)
            } catch (stopped: CancellationException) {
                throw stopped
            } catch (error: Exception) {
                _uiState.update { it.copy(failure = error.words) }
            }
        }
    }
}
