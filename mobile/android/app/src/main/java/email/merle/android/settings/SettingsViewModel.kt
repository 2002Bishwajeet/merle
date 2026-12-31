package email.merle.android.settings

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import email.merle.android.data.MailRepository
import email.merle.android.data.attempt
import email.merle.android.data.words
import email.merle.core.MailStore
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.stateIn

class SettingsViewModel(private val mail: MailRepository) : ViewModel() {
    private val undoSeconds = MutableStateFlow<UInt?>(null)
    val uiState: StateFlow<SettingsUiState> = combine(mail.looks, mail.hidesMail, undoSeconds) { looks, hidesMail, seconds -> SettingsUiState(looks.appearance, hidesMail, seconds) }
        .stateIn(viewModelScope, SharingStarted.Eagerly, SettingsUiState(mail.looks.value.appearance, mail.hidesMail.value))

    init {
        attempt { undoSeconds.value = mail.read(MailStore::undoSeconds) }
    }

    fun setUndoSeconds(seconds: UInt) = attempt {
        mail.read { it.setUndoSeconds(seconds) }
        undoSeconds.value = seconds
    }

    fun hideMail(hides: Boolean) = attempt { mail.hideMail(hides) }

    private fun attempt(work: suspend () -> Unit) = attempt({ mail.tell(it.words) }, work)
}
