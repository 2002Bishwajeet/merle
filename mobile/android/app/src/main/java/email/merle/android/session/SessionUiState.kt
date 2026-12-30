package email.merle.android.session

import androidx.compose.runtime.Immutable
import email.merle.android.data.Words
import email.merle.core.MailAccount

/** Whose mail is on this phone, and how the sync that keeps it coming goes. */
@Immutable
data class SessionUiState(val phase: Phase = Phase.Opening, val link: Link = Link.Connecting, val signInAgain: SignInAgain? = null, val unsent: List<Unsent> = emptyList()) {
    sealed interface Phase {
        data object Opening : Phase

        data class Failed(val reason: Words) : Phase

        data object SignedOut : Phase

        data class SignedIn(val account: MailAccount) : Phase
    }

    /** The message [draft] that came back, and why. */
    data class Unsent(val draft: ULong, val reason: String)

    /** The sheet for a new password, while it is open. */
    data class SignInAgain(val isBusy: Boolean = false, val failure: Words? = null)
}
