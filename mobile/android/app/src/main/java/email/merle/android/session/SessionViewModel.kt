package email.merle.android.session

import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.foundation.text.input.clearText
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import email.merle.android.R
import email.merle.android.data.MailRepository
import email.merle.android.data.Notice
import email.merle.android.data.Words
import email.merle.android.data.attempt
import email.merle.android.data.words
import email.merle.android.session.SessionUiState.Phase
import email.merle.android.session.SessionUiState.SignInAgain
import email.merle.android.signin.typed
import email.merle.core.MailAccount
import email.merle.core.MailException
import email.merle.core.SyncNews
import email.merle.core.checkPassword
import java.time.Duration
import java.time.Instant
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.onSubscription
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull

/** How long the sync goes on for a message that is being sent, once the app left the screen. */
private const val SENDING_MOST = 5 * 60_000L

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
    private var leaving: Job? = null
    private var waking: Job? = null

    init {
        attempt({ error -> _uiState.update { it.copy(phase = Phase.Failed(error.words)) } }) {
            if (begin()) openInbox() else _uiState.update { it.copy(phase = Phase.SignedOut) }
        }
        // Without a sync there is no news of what was sent: why it stays here is said instead.
        viewModelScope.launch {
            combine(mail.sending, uiState.map { it.link.stopped }.distinctUntilChanged(), ::Pair).collectLatest { (sending, reason) ->
                val (draft, leaves) = sending.maxByOrNull { it.value } ?: return@collectLatest
                if (reason == null) return@collectLatest
                delayUntil(leaves)
                mail.tell(Notice(reason, newsOf = draft))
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

    /** The app comes on screen or leaves it, which it does [forAnother] when it opened that itself, as to pick a file. */
    fun isOnScreen(isOnScreen: Boolean, forAnother: Boolean = false) {
        if (isOnScreen == this.isOnScreen) return
        this.isOnScreen = isOnScreen
        waking?.cancel()
        if (isOnScreen) {
            waking = attempt({ mail.tell(it.words) }) { mail.wakeSnoozed() }
            viewModelScope.launch { mail.takeBackCopies() }
        }
        if (!isOnScreen) return leave(forAnother)
        if (leaving?.isActive == true) {
            leaving?.cancel()
            // The sync goes on with what is being sent, unless it ended meanwhile.
            if (_uiState.value.link !is Link.Ended) return
        }
        restart()
    }

    /**
     * Ends the sync, once what is due went out or can't for now, but never while the server is given a message. Nobody can
     * undo one any more, so none waits for that, but [forAnother] app's screen the user may still be back in time.
     * ponytail: the system may freeze an app off the screen before that; the message then waits until it is back.
     * Sending there for sure takes a job of the system's, which comes with the background sync (#913).
     */
    private fun leave(forAnother: Boolean) {
        leaving = viewModelScope.launch {
            withTimeoutOrNull(SENDING_MOST) {
                if (forAnother) {
                    mail.handingOver.first { it == 0 }
                    mail.sending.value.values.maxOrNull()?.let { delayUntil(it) }
                }
                sendUndoable()
                if (mail.handingOver.value > 0) {
                    mail.handingOver.first { it == 0 }
                    sendUndoable()
                }
                combine(mail.changed.onSubscription { emit(Unit) }, uiState.map { it.link }) { _, link -> link }.first { !isSending(it) }
            }
            restart()
        }
    }

    private suspend fun isSending(link: Link) = link.stopped == null && try {
        mail.isSending(isReachable = link.trouble == null)
    } catch (_: MailException) {
        false
    }

    private suspend fun delayUntil(time: Instant) = delay(Duration.between(Instant.now(), time).toMillis() + 1)

    private suspend fun sendUndoable() = attempt({ mail.tell(it.words) }) { mail.sendUndoableNow() }.join()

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
            is SyncNews.Changed, is SyncNews.NotSent -> return
            is SyncNews.Problem -> return mail.tell(Words.Said(news.words))
            is SyncNews.Sent -> return mail.tell(Notice(Words.Own(R.string.message_sent), newsOf = news.draft))
            is SyncNews.Queued -> return mail.tell(Notice(Words.Own(R.string.message_queued), newsOf = news.draft))
            is SyncNews.InStep -> Link.InStep
            is SyncNews.Waiting -> Link.Waiting(Words.Said(news.reason))
            is SyncNews.Refused -> Link.Refused(Words.Said(news.reason))
            is SyncNews.Ended -> Link.Ended(Words.Said(news.reason))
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
