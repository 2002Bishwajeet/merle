package email.merle.android.session

import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.foundation.text.input.clearText
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import email.merle.android.R
import email.merle.android.data.MailRepository
import email.merle.android.data.Words
import email.merle.android.data.words
import email.merle.android.session.SessionUiState.Phase
import email.merle.android.session.SessionUiState.SignInAgain
import email.merle.core.MailAccount
import email.merle.core.SyncNews
import kotlinx.coroutines.CancellationException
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
        viewModelScope.launch {
            try {
                if (begin()) openInbox() else _uiState.update { it.copy(phase = Phase.SignedOut) }
            } catch (stopped: CancellationException) {
                throw stopped
            } catch (error: Exception) {
                _uiState.update { it.copy(phase = Phase.Failed(error.words)) }
            }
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
        syncing = viewModelScope.launch {
            _uiState.update { it.copy(link = Link.Connecting) }
            try {
                if (!mail.sync(account.id, ::hear)) {
                    _uiState.update { it.copy(link = Link.Refused(Words.Own(R.string.password_gone, Words.Said(account.person.email)))) }
                }
            } catch (stopped: CancellationException) {
                throw stopped
            } catch (error: Exception) {
                _uiState.update { it.copy(link = Link.Ended(error.words)) }
            }
        }
    }

    fun hear(news: SyncNews) {
        val link = when (news) {
            is SyncNews.Inbox -> if (news.stored < news.total) Link.GettingMail(news.stored, news.total) else Link.InStep
            is SyncNews.Changed -> return
            is SyncNews.Problem -> return mail.tell(Words.Said(news.words))
            is SyncNews.InStep -> Link.InStep
            is SyncNews.Waiting -> Link.Waiting(Words.Said(news.reason))
            is SyncNews.Ended -> if (news.signIn) Link.Refused(Words.Said(news.reason)) else Link.Ended(Words.Said(news.reason))
        }
        _uiState.update { it.copy(link = link) }
    }

    fun askToSignInAgain() = _uiState.update { it.copy(signInAgain = SignInAgain()) }

    fun closeSignInAgain() {
        newPassword.clearText()
        _uiState.update { it.copy(signInAgain = null) }
    }

    /** Signs in with the new password, and goes on with the sync. */
    fun signInAgain() {
        val account = account ?: return
        if (_uiState.value.signInAgain?.isBusy != false) return
        val password = newPassword.text.toString()
        if (password.isEmpty()) {
            _uiState.update { it.copy(signInAgain = SignInAgain(failure = Words.Own(R.string.enter_password))) }
            return
        }
        _uiState.update { it.copy(signInAgain = SignInAgain(isBusy = true)) }
        viewModelScope.launch {
            try {
                mail.signInAgain(account, password)
                closeSignInAgain()
                restart()
            } catch (stopped: CancellationException) {
                throw stopped
            } catch (error: Exception) {
                _uiState.update { it.copy(signInAgain = it.signInAgain?.copy(isBusy = false, failure = error.words)) }
            }
        }
    }
}
