package email.merle.android.notifications

import androidx.lifecycle.ViewModel
import email.merle.android.data.MailRepository
import email.merle.android.data.attempt
import email.merle.android.data.words
import email.merle.core.MailStore
import email.merle.core.NoticeSettings
import email.merle.core.NotifyMail
import email.merle.core.NotifyShows
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

/** What notifications say and when, and whether there are any: that takes the system's leave as well. */
class NotificationsViewModel(private val mail: MailRepository) : ViewModel() {
    private val _uiState = MutableStateFlow(NotificationsUiState())
    val uiState: StateFlow<NotificationsUiState> = _uiState.asStateFlow()

    /** What was chosen is kept in that order, and nothing is read over it meanwhile. */
    private val keeping = Mutex()

    val isAllowed: Boolean get() = mail.notifications?.isAllowed == true

    /** Also after the app was away: the system's answer can change in its own settings. */
    fun load() = attempt({ error -> _uiState.update { it.copy(failure = error.words) } }) { keeping.withLock { read() } }

    private suspend fun read() {
        val settings = mail.read(MailStore::noticeSettings)
        _uiState.update { it.copy(settings = settings, isAllowed = isAllowed, wasRefused = it.wasRefused && !isAllowed) }
    }

    fun asking() = _uiState.update { it.copy(isAsking = true) }

    /** Turns them on, or leaves them off where the system doesn't allow them. */
    fun turnOn() {
        val allowed = isAllowed
        _uiState.update { it.copy(isAsking = false, isAllowed = allowed, wasRefused = !allowed) }
        if (allowed) change({ it.copy(on = true) }) { it.setNoticesOn(true) }
    }

    fun turnOff() = change({ it.copy(on = false) }) { it.setNoticesOn(false) }

    fun show(shows: NotifyShows) = change({ it.copy(shows = shows) }) { it.setNoticeShows(shows) }

    fun tellOf(notified: NotifyMail, account: ULong) = change({ settings ->
        settings.copy(accounts = settings.accounts.map { if (it.account == account) it.copy(mail = notified) else it })
    }) { it.setNoticeMail(account, notified) }

    fun setQuietHours(on: Boolean) = change({ it.copy(quietHours = on) }) { it.setQuietHours(on) }

    fun setQuietTimes(from: UShort, to: UShort) = change({ it.copy(quietFrom = from, quietTo = to) }) { it.setQuietTimes(from, to) }

    fun setQuietWeekends(on: Boolean) = change({ it.copy(quietWeekends = on) }) { it.setQuietWeekends(on) }

    /** Shows it at once, and what the store has after all when it can't be kept. */
    private fun change(edit: (NoticeSettings) -> NoticeSettings, keep: (MailStore) -> Unit) {
        _uiState.update { it.copy(settings = it.settings?.let(edit), failure = null) }
        attempt({ error -> _uiState.update { it.copy(failure = error.words) } }) {
            keeping.withLock {
                try {
                    mail.read(keep)
                } catch (error: Exception) {
                    read()
                    throw error
                }
            }
        }
    }
}
