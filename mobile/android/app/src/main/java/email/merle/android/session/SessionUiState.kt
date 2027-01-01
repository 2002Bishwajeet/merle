package email.merle.android.session

import androidx.compose.runtime.Immutable
import androidx.compose.ui.graphics.ImageBitmap
import email.merle.android.data.Words
import email.merle.core.MailAccount
import java.time.Instant

/** Whose mail is on this phone, and how the syncs that keep it coming go. */
@Immutable
data class SessionUiState(
    val phase: Phase = Phase.Opening,
    val accounts: List<MailAccount> = emptyList(),
    /** How the sync of each account goes. */
    val links: Map<ULong, Link> = emptyMap(),
    /** Since when the servers refuse the password they had. */
    val refusals: Map<ULong, Instant> = emptyMap(),
    val signInAgain: SignInAgain? = null,
    /** Of the accounts that have one. */
    val photos: Map<ULong, ImageBitmap> = emptyMap(),
) {
    sealed interface Phase {
        data object Opening : Phase

        data class Failed(val reason: Words) : Phase

        data object SignedOut : Phase

        data object SignedIn : Phase
    }

    /** The sheet for a new password of [account], while it is open. */
    data class SignInAgain(val account: ULong, val isBusy: Boolean = false, val failure: Words? = null)

    fun link(account: ULong): Link = links[account] ?: Link.Connecting

    /** Why nothing goes out; null while any account still can. What stops only one is said above the list. */
    val stopped: Words?
        get() {
            val reasons = accounts.map { link(it.id).stopped }
            return if (null in reasons) null else reasons.firstOrNull()
        }

    /**
     * Whether what is handed over goes out by itself.
     * ponytail: any account that can send will do, as the store doesn't say whose message is due. The time off the screen
     * ends either way.
     */
    val canSend: Boolean get() = accounts.any { link(it.id).trouble == null }
}
