package email.merle.android.account

import androidx.compose.runtime.Immutable
import email.merle.android.data.Words
import email.merle.core.AccountRemoval

@Immutable
data class AccountUiState(
    /** How the test of its connection went; null before one. */
    val connection: Connection? = null,
    /** What would go with it, while that is asked. */
    val removal: AccountRemoval? = null,
    val isRemoving: Boolean = false,
) {
    sealed interface Connection {
        data object Testing : Connection

        data object Works : Connection

        data class Failed(val reason: Words) : Connection
    }
}
