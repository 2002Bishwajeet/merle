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
import email.merle.core.AccountDetails
import email.merle.core.MailException
import email.merle.core.ServerForm
import email.merle.core.SyncNews
import email.merle.core.checkPassword
import java.time.Duration
import java.time.Instant
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.onSubscription
import kotlinx.coroutines.flow.receiveAsFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull

/** How long the syncs go on for a message that is being sent, once the app left the screen. */
private const val SENDING_MOST = 5 * 60_000L

/**
 * Whose mail is on this phone, and the syncs that keep it coming while the app is on screen, one for each account. It
 * outlives every screen: the ones that need mail come after it.
 */
class SessionViewModel(private val mail: MailRepository) : ViewModel() {
    private val _uiState = MutableStateFlow(SessionUiState())
    val uiState: StateFlow<SessionUiState> = _uiState.asStateFlow()

    /** The new password being typed, which is kept nowhere else. */
    val newPassword = TextFieldState()

    private val newlyRefused = Channel<ULong>(Channel.BUFFERED)

    /** The accounts whose server refuses the password from now on, for TalkBack to say so once. */
    val refused: Flow<ULong> = newlyRefused.receiveAsFlow()

    private var isOnScreen = false
    private val syncing = mutableMapOf<ULong, Job>()
    private var leaving: Job? = null
    private var waking: Job? = null

    init {
        attempt({ error -> _uiState.update { it.copy(phase = Phase.Failed(error.words)) } }) {
            val accounts = mail.read { it.accounts() }
            // An account that is gone leaves its number to the next.
            val refusals = if (accounts.isEmpty()) emptyMap() else mail.refusals()
            val photos = mail.photos(accounts)
            _uiState.update { it.copy(phase = if (accounts.isEmpty()) Phase.SignedOut else Phase.SignedIn, accounts = accounts, refusals = refusals, photos = photos) }
            for (account in accounts) restart(account.id)
            attempt({ mail.tell(it.words) }) { uiState.map { it.refusals }.distinctUntilChanged().collect { mail.keepRefusals(it) } }
        }
        // Without a sync there is no news of what was sent: why it stays here is said instead.
        viewModelScope.launch {
            combine(mail.sending, uiState.map { it.stopped }.distinctUntilChanged(), ::Pair).collectLatest { (sending, reason) ->
                val (draft, leaves) = sending.maxByOrNull { it.value } ?: return@collectLatest
                if (reason == null) return@collectLatest
                delayUntil(leaves)
                mail.tell(Notice(reason, newsOf = draft))
            }
        }
    }

    /** Its servers took [account], whose mail then comes in. */
    suspend fun added(account: ULong) {
        readAccounts()
        accepted(account)
        restart(account)
    }

    private suspend fun readAccounts() {
        val accounts = mail.read { it.accounts() }
        val photos = mail.photos(accounts)
        _uiState.update { it.copy(accounts = accounts, photos = photos) }
    }

    /** Has [account] send its mail as [name], or as its address without one. */
    suspend fun rename(account: ULong, name: String) {
        mail.change { it.renameAccount(account, name) }
        readAccounts()
    }

    /** The same, for a page that is gone by the time it is done. */
    fun renameLater(account: ULong, name: String) = attempt({ mail.tell(it.words) }) { rename(account, name) }

    /** Draws [account] with the picture [png], or without one. */
    suspend fun setPhoto(account: ULong, png: ByteArray?) {
        mail.read { it.setAccountPhoto(account, png) }
        readAccounts()
    }

    /** Signs in with the password this phone has. A sync that was refused goes on when it works. */
    suspend fun testConnection(account: ULong) {
        mail.testConnection(account)
        if (account !in _uiState.value.refusals) return
        accepted(account)
        restart(account)
    }

    /** Has [account] use other servers or another password, which its sync goes on with; with those it had when it can't. */
    suspend fun changeServers(account: AccountDetails, typed: String, form: ServerForm) = withContext(NonCancellable) {
        syncing[account.id]?.cancelAndJoin()
        try {
            mail.changeServers(account, typed, form)
            accepted(account.id)
        } finally {
            restart(account.id)
        }
    }

    /** Takes [account] off this phone. Without another it is a new one again. */
    suspend fun remove(account: ULong) = withContext(NonCancellable) {
        syncing[account]?.cancelAndJoin()
        try {
            mail.removeAccount(account)
        } finally {
            readAccounts()
            if (_uiState.value.accounts.any { it.id == account }) {
                restart(account)
            } else {
                syncing.remove(account)?.cancel()
                _uiState.update { it.copy(phase = if (it.accounts.isEmpty()) Phase.SignedOut else it.phase, links = it.links - account, refusals = it.refusals - account) }
            }
        }
    }

    fun openInbox() = _uiState.update { it.copy(phase = Phase.SignedIn) }

    /** The app comes on screen or leaves it, which it does [forAnother] when it opened that itself, as to pick a file. */
    fun isOnScreen(isOnScreen: Boolean, forAnother: Boolean = false) {
        if (isOnScreen == this.isOnScreen) return
        this.isOnScreen = isOnScreen
        mail.isInFront(isOnScreen)
        waking?.cancel()
        if (isOnScreen) {
            waking = attempt({ mail.tell(it.words) }) { mail.wakeSnoozed() }
            viewModelScope.launch { mail.takeBackCopies() }
        }
        if (!isOnScreen) return leave(forAnother)
        if (leaving?.isActive == true) {
            leaving?.cancel()
            // The syncs go on with what is being sent, but for those that ended meanwhile.
            return restartEnded()
        }
        for (account in _uiState.value.accounts) restart(account.id)
    }

    /**
     * Ends the syncs, once what is due went out or can't for now, but never while the server is given a message. Nobody can
     * undo one any more, so none waits for that, but [forAnother] app's screen the user may still be back in time.
     * The system may freeze an app off the screen before that; the message then goes out with the next check.
     */
    private fun leave(forAnother: Boolean) {
        attempt({}) { mail.planChecks() }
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
                combine(mail.changed.onSubscription { emit(Unit) }, uiState) { _, state -> state }.first { !isSending(it) }
            }
            syncing.values.forEach(Job::cancel)
            attempt({}) { mail.planChecks() }
        }
    }

    private suspend fun isSending(state: SessionUiState) = state.stopped == null && try {
        mail.isSending(isReachable = state.canSend)
    } catch (_: MailException) {
        false
    }

    private suspend fun delayUntil(time: Instant) = delay(Duration.between(Instant.now(), time).toMillis() + 1)

    private suspend fun sendUndoable() = attempt({ mail.tell(it.words) }) { mail.sendUndoableNow() }.join()

    /** Checks for new mail, and starts the syncs that ended again. */
    fun checkNow() {
        restartEnded()
        viewModelScope.launch { mail.checkNow() }
    }

    private fun restartEnded() {
        for ((account) in _uiState.value.links.filterValues { it is Link.Ended }) restart(account)
    }

    /** Ends the running sync of [account], and starts another while the app is on screen or still has to send. */
    private fun restart(account: ULong) {
        syncing[account]?.cancel()
        if (!isOnScreen && leaving?.isActive != true) return
        val failed = { error: Exception -> link(account, if (error is MailException.NoPassword) Link.NoPassword(error.words) else Link.Ended(error.words)) }
        syncing[account] = attempt(failed) {
            link(account, Link.Connecting)
            mail.sync(account) { hear(it, account) }
        }
    }

    private fun link(account: ULong, link: Link) = _uiState.update { it.copy(links = it.links + (account to link)) }

    fun hear(news: SyncNews, account: ULong) {
        val link = when (news) {
            is SyncNews.Inbox -> Link.GettingMail(news.stored, news.total)
            is SyncNews.Changed, is SyncNews.NotSent, is SyncNews.Notices -> return
            is SyncNews.Problem -> return mail.tell(Words.Said(news.words))
            is SyncNews.Sent -> return mail.tell(Notice(Words.Own(R.string.message_sent), newsOf = news.draft))
            is SyncNews.Queued -> return mail.tell(Notice(Words.Own(R.string.message_queued), newsOf = news.draft))
            is SyncNews.InStep -> Link.InStep
            is SyncNews.Waiting -> Link.Waiting(Words.Said(news.reason))
            is SyncNews.Refused -> Link.Refused(Words.Said(news.reason))
            is SyncNews.Ended -> Link.Ended(Words.Said(news.reason))
        }
        link(account, link)
        when (link) {
            is Link.GettingMail, Link.InStep -> accepted(account)
            is Link.Refused -> refused(account)
            else -> Unit
        }
    }

    /** Keeps the day of the first refusal, which is news once. */
    private fun refused(account: ULong) {
        if (account in _uiState.value.refusals) return
        _uiState.update { it.copy(refusals = it.refusals + (account to Instant.now())) }
        newlyRefused.trySend(account)
    }

    /** The server of [account] took its password. */
    private fun accepted(account: ULong) = _uiState.update { it.copy(refusals = it.refusals - account) }

    fun askToSignInAgain(account: ULong) = _uiState.update { it.copy(signInAgain = SignInAgain(account)) }

    fun closeSignInAgain() {
        newPassword.clearText()
        _uiState.update { it.copy(signInAgain = null) }
    }

    /** Signs in with the new password, and goes on with the sync. */
    fun signInAgain() {
        val asked = _uiState.value.signInAgain?.takeIf { !it.isBusy } ?: return
        _uiState.update { it.copy(signInAgain = asked.copy(isBusy = true, failure = null)) }
        attempt({ error -> _uiState.update { it.copy(signInAgain = asked.copy(failure = error.words)) } }) {
            val password = newPassword.typed
            checkPassword(password)
            mail.signInAgain(asked.account, password)
            closeSignInAgain()
            accepted(asked.account)
            restart(asked.account)
        }
    }
}
