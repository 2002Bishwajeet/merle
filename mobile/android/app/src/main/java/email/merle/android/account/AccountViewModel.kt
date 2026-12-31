package email.merle.android.account

import android.graphics.ImageDecoder
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.foundation.text.input.setTextAndPlaceCursorAtEnd
import androidx.compose.runtime.snapshotFlow
import androidx.lifecycle.ViewModel
import email.merle.android.R
import email.merle.android.account.AccountUiState.Connection
import email.merle.android.data.MailRepository
import email.merle.android.data.Words
import email.merle.android.data.attempt
import email.merle.android.data.words
import email.merle.android.session.SessionViewModel
import email.merle.android.signin.typed
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.withContext

/** One [account]: how others and this phone name and draw it, and the way to take it off this phone. [removed] hears that. */
class AccountViewModel(private val mail: MailRepository, private val session: SessionViewModel, private val account: ULong, private val removed: () -> Unit) : ViewModel() {
    private val _uiState = MutableStateFlow(AccountUiState())
    val uiState: StateFlow<AccountUiState> = _uiState.asStateFlow()

    /** The name others see, which is saved as it is typed. */
    val name = TextFieldState()

    /** As it was saved last; null until it is read. */
    private var savedName: String? = null

    init {
        attempt {
            val saved = mail.read { it.accountDetails(account) }.name
            name.setTextAndPlaceCursorAtEnd(saved)
            savedName = saved
            snapshotFlow { name.typed }.collect { typed ->
                if (typed == savedName) return@collect
                session.rename(account, typed)
                savedName = typed
            }
        }
    }

    /** What was typed last, just before the page was left. */
    override fun onCleared() {
        if (savedName != null && savedName != name.typed) session.renameLater(account, name.typed)
    }

    fun usePhoto(picture: ImageDecoder.Source) = attempt {
        val png = try {
            withContext(Dispatchers.IO) { squarePhoto(picture) }
        } catch (stopped: CancellationException) {
            throw stopped
        } catch (_: Exception) {
            return@attempt mail.tell(Words.Own(R.string.unreadable_photo))
        }
        session.setPhoto(account, png)
    }

    fun removePhoto() = attempt { session.setPhoto(account, null) }

    fun testConnection() {
        if (_uiState.value.connection == Connection.Testing) return
        val show = { connection: Connection -> _uiState.update { it.copy(connection = connection) } }
        show(Connection.Testing)
        attempt({ show(Connection.Failed(it.words)) }) {
            session.testConnection(account)
            show(Connection.Works)
        }
    }

    fun askToRemove() = attempt {
        val removal = mail.read { it.accountRemoval(account) }
        _uiState.update { it.copy(removal = removal) }
    }

    /** Removes it if that is the answer. */
    fun remove(removes: Boolean) {
        _uiState.update { it.copy(removal = null, isRemoving = removes) }
        if (!removes) return
        savedName = null
        attempt {
            try {
                session.remove(account)
            } finally {
                _uiState.update { it.copy(isRemoving = false) }
                if (session.uiState.value.accounts.none { it.id == account }) removed()
            }
        }
    }

    private fun attempt(work: suspend () -> Unit) = attempt({ mail.tell(it.words) }, work)
}
