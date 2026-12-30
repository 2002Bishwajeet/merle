package email.merle.android.session

import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.foundation.text.input.clearText
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import email.merle.android.R
import email.merle.android.data.MailRepository
import email.merle.android.data.Words
import email.merle.android.data.attempt
import email.merle.android.data.words
import email.merle.android.session.SessionUiState.Phase
import email.merle.android.session.SessionUiState.SignInAgain
import email.merle.android.session.SessionUiState.Unsent
import email.merle.android.signin.typed
import email.merle.core.MailAccount
import email.merle.core.MailException
import email.merle.core.SyncNews
import email.merle.core.checkPassword
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

/**
 * Whose mail is on this phone, and the sync that keeps it coming while the app is on screen. It outlives every
 * screen: the ones that need mail come after it.
 */
class SessionViewModel(private val mail: MailRepository) : ViewModel() {
    private val _uiState = MutableStateFlow(SessionUiState())
    val uiState: StateFlow<SessionUiState> = _uiState.asStateFlow()

    /** The new password being typed, which is kept nowhere else. */
    val newPassword = TextFieldState()

    private var account: MailAccount? = null
    private var isOnScreen = false
    private var syncing: Job? = null

    init {
        attempt({ error -> _uiState.update { it.copy(phase = Phase.Failed(error.words)) } }) {
            if (begin()) openInbox() else _uiState.update { it.copy(phase = Phase.SignedOut) }
        }
    }

    /** Reads whose mail this is and starts its sync; false without an account. */
    suspend fun begin(): Boolean {
        account = mail.read { it.accounts().firstOrNull() } ?: return false
        restart()
        return true
    }

    fun openInbox() {
        account?.let { its -> _uiState.update { it.copy(phase = Phase.SignedIn(its)) } }
    }

    fun isOnScreen(isOnScreen: Boolean) {
        if (isOnScreen == this.isOnScreen) return
        this.isOnScreen = isOnScreen
        restart()
    }

    /** Checks for new mail, and starts a sync that ended again. */
    fun checkNow() {
        if (_uiState.value.link is Link.Ended) restart() else viewModelScope.launch { mail.checkNow() }
    }

    /** Ends the running sync, and starts another while the app is on screen. */
    private fun restart() {
        syncing?.cancel()
        val account = account
        if (!isOnScreen || account == null) return
        val failed = { error: Exception ->
            _uiState.update { it.copy(link = if (error is MailException.NoPassword) Link.Refused(error.words) else Link.Ended(error.words)) }
        }
        syncing = attempt(failed) {
            _uiState.update { it.copy(link = Link.Connecting) }
            mail.sync(account.id, ::hear)
        }
    }

    fun hear(news: SyncNews) {
        val link = when (news) {
            is SyncNews.Inbox -> Link.GettingMail(news.stored, news.total)
            is SyncNews.Changed -> return
            is SyncNews.Problem -> return mail.tell(Words.Said(news.words))
            is SyncNews.Sent -> return mail.tell(Words.Own(R.string.message_sent))
            is SyncNews.NotSent -> {
                forget(news.draft)
                return _uiState.update { it.copy(unsent = it.unsent + Unsent(news.draft, news.words)) }
            }
            is SyncNews.InStep -> Link.InStep
            is SyncNews.Waiting -> Link.Waiting(Words.Said(news.reason))
            is SyncNews.Refused -> Link.Refused(Words.Said(news.reason))
            is SyncNews.Ended -> Link.Ended(Words.Said(news.reason))
        }
        _uiState.update { it.copy(link = link) }
    }

    /** The message [draft], which wasn't sent, is being seen to. */
    fun forget(draft: ULong) = _uiState.update { state -> state.copy(unsent = state.unsent.filter { it.draft != draft }) }

    fun askToSignInAgain() = _uiState.update { it.copy(signInAgain = SignInAgain()) }

    fun closeSignInAgain() {
        newPassword.clearText()
        _uiState.update { it.copy(signInAgain = null) }
    }

    /** Signs in with the new password, and goes on with the sync. */
    fun signInAgain() {
        val account = account ?: return
        if (_uiState.value.signInAgain?.isBusy != false) return
        _uiState.update { it.copy(signInAgain = SignInAgain(isBusy = true)) }
        attempt({ error -> _uiState.update { it.copy(signInAgain = SignInAgain(failure = error.words)) } }) {
            val password = newPassword.typed
            checkPassword(password)
            mail.signInAgain(account.id, password)
            closeSignInAgain()
            restart()
        }
    }
}
