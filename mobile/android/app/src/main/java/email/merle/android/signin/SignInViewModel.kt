package email.merle.android.signin

import androidx.compose.foundation.text.input.clearText
import androidx.lifecycle.SavedStateHandle
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import email.merle.android.R
import email.merle.android.data.MailRepository
import email.merle.android.data.Words
import email.merle.android.data.words
import email.merle.android.signin.SignInUiState.Failure
import email.merle.android.signin.SignInUiState.Field
import email.merle.android.signin.SignInUiState.Step
import email.merle.core.BrowserSignIn
import email.merle.core.FormException
import email.merle.core.FoundServers
import email.merle.core.MailException
import email.merle.core.checkEmail
import email.merle.core.checkForm
import email.merle.core.findServers
import email.merle.core.serverForm
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

private const val ADDRESS = "address"

/**
 * Adding an account: the address, then its password, and the servers only when they can't be found or don't work.
 * [signedIn] is told once an account is kept.
 */
class SignInViewModel(
    private val mail: MailRepository,
    private val saved: SavedStateHandle,
    private val find: suspend (String) -> FoundServers? = { withContext(Dispatchers.IO) { findServers(it) } },
    private val signedIn: suspend () -> Unit,
) : ViewModel() {
    // Making an app password takes a trip to the browser, during which Android may end the app.
    private val address: String = saved[ADDRESS] ?: ""
    private val _uiState = MutableStateFlow(SignInUiState(path = if (address.isEmpty()) emptyList() else listOf(Step.ADDRESS)))
    val uiState: StateFlow<SignInUiState> = _uiState.asStateFlow()
    val fields = SignInFields(address)

    fun start() = _uiState.update { it.copy(path = listOf(Step.ADDRESS)) }

    fun back() = _uiState.update { it.copy(path = it.path.dropLast(1), failure = null) }

    fun changeServers() = _uiState.update { it.copy(path = it.path + Step.SERVERS, failure = null) }

    /**
     * Looks up the servers of the address typed. Ones that the network could have forged are shown before a password
     * goes there.
     */
    fun lookUp() = attempt {
        val email = checkEmail(fields.address.typed)
        saved[ADDRESS] = email
        val found = find(email)
        if (_uiState.value.step != Step.ADDRESS) return@attempt
        if (found?.browser == BrowserSignIn.MICROSOFT) {
            _uiState.update { it.copy(failure = Failure(Field.EMAIL, Words.Own(R.string.microsoft_later))) }
            return@attempt
        }
        if (email != _uiState.value.email) fields.password.clearText()
        fields.servers = serverForm(email, found?.servers)
        val next = if (found == null || found.warning != null) Step.SERVERS else Step.PASSWORD
        _uiState.update { it.copy(path = it.path + next, email = email, found = found) }
    }

    /**
     * Signs in, and keeps the account once both servers took the password. What the servers refuse is corrected on the
     * page that has everything; without a connection there is nothing to correct.
     */
    fun signIn() = attempt {
        val email = _uiState.value.email
        val password = fields.password.typed
        val servers = checkForm(email, password, fields.servers, _uiState.value.found?.servers)
        try {
            mail.signIn(email, password, servers)
        } catch (error: Exception) {
            _uiState.update { if (error is MailException.Offline || it.step == Step.SERVERS) it else it.copy(path = it.path + Step.SERVERS) }
            throw error
        }
        fields.password.clearText()
        signedIn()
        _uiState.update { it.copy(path = listOf(Step.GETTING)) }
    }

    private fun attempt(work: suspend () -> Unit) {
        if (_uiState.value.isBusy) return
        _uiState.update { it.copy(isBusy = true, failure = null) }
        viewModelScope.launch {
            try {
                work()
            } catch (stopped: CancellationException) {
                throw stopped
            } catch (error: Exception) {
                _uiState.update { it.copy(failure = Failure(fieldOf(error), error.words)) }
            } finally {
                _uiState.update { it.copy(isBusy = false) }
            }
        }
    }
}

private fun fieldOf(error: Exception): Field? = when (error) {
    is FormException.Email -> Field.EMAIL
    is FormException.Password, is MailException.SignInRefused -> Field.PASSWORD
    is FormException.ImapHost -> Field.IMAP_HOST
    is FormException.ImapPort -> Field.IMAP_PORT
    is FormException.SmtpHost -> Field.SMTP_HOST
    is FormException.SmtpPort -> Field.SMTP_PORT
    else -> null
}
