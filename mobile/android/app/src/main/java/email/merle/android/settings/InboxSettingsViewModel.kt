package email.merle.android.settings

import androidx.lifecycle.ViewModel
import email.merle.android.data.MailRepository
import email.merle.android.data.attempt
import email.merle.android.data.words
import email.merle.android.list.Swipes
import email.merle.android.list.setSwipes
import email.merle.android.list.swipes
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

class InboxSettingsViewModel(private val mail: MailRepository) : ViewModel() {
    private val _swipes = MutableStateFlow(Swipes())
    val swipes: StateFlow<Swipes> = _swipes.asStateFlow()

    init {
        attempt { _swipes.value = mail.swipes() }
    }

    fun setSwipes(swipes: Swipes) = attempt {
        _swipes.value = swipes
        mail.setSwipes(swipes)
    }

    private fun attempt(work: suspend () -> Unit) = attempt({ mail.tell(it.words) }, work)
}
