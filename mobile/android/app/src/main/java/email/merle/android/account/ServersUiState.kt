package email.merle.android.account

import androidx.compose.runtime.Immutable
import email.merle.android.data.Words
import email.merle.android.signin.SignInUiState.Failure
import email.merle.android.signin.SignInUiState.Field
import email.merle.core.AccountDetails

@Immutable
data class ServersUiState(
    /** The account as it is; null until it is read. */
    val account: AccountDetails? = null,
    val isBusy: Boolean = false,
    val failure: Failure? = null,
    val isSaved: Boolean = false,
) {
    fun words(field: Field?): Words? = failure?.takeIf { it.field == field }?.words
}
