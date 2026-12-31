package email.merle.android.settings

import androidx.lifecycle.ViewModel
import email.merle.android.data.MailRepository
import email.merle.android.data.attempt
import email.merle.android.data.words
import email.merle.core.Looks
import kotlinx.coroutines.flow.StateFlow

class AppearanceViewModel(private val mail: MailRepository) : ViewModel() {
    val looks: StateFlow<Looks> = mail.looks

    fun choose(looks: Looks) = attempt({ mail.tell(it.words) }) { mail.choose(looks) }
}
