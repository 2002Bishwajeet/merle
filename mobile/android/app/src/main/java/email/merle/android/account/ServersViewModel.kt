package email.merle.android.account

import androidx.compose.foundation.text.input.clearText
import androidx.lifecycle.ViewModel
import email.merle.android.R
import email.merle.android.data.MailRepository
import email.merle.android.data.Words
import email.merle.android.data.attempt
import email.merle.android.data.words
import email.merle.android.session.SessionViewModel
import email.merle.android.signin.SignInFields
import email.merle.android.signin.SignInUiState.Failure
import email.merle.android.signin.fieldOf
import email.merle.android.signin.typed
import email.merle.core.serverForm
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update

/** The servers of [account] and its password, which is empty until a new one is typed. */
class ServersViewModel(private val mail: MailRepository, private val session: SessionViewModel, account: ULong) : ViewModel() {
    private val _uiState = MutableStateFlow(ServersUiState())
    val uiState: StateFlow<ServersUiState> = _uiState.asStateFlow()
    val fields = SignInFields("")

    init {
        attempt(::fail) {
            val details = mail.read { it.accountDetails(account) }
            fields.servers = serverForm(details.email, details.servers)
            _uiState.update { it.copy(account = details) }
        }
    }

    /** Signs in with what is there, and keeps it once both servers took it. */
    fun save() {
        val state = _uiState.value
        if (state.account == null || state.isBusy || state.isSaved) return
        _uiState.update { it.copy(isBusy = true, failure = null) }
        attempt(::fail) {
            session.changeServers(state.account, fields.password.typed, fields.servers)
            fields.password.clearText()
            mail.tell(Words.Own(R.string.servers_saved))
            _uiState.update { it.copy(isBusy = false, isSaved = true) }
        }
    }

    private fun fail(error: Exception) = _uiState.update { it.copy(isBusy = false, failure = Failure(fieldOf(error), error.words)) }
}
