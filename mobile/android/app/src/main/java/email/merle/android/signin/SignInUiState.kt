package email.merle.android.signin

import androidx.compose.runtime.Immutable
import email.merle.android.data.Words
import email.merle.core.FoundServers

/** Adding an account, a question at a time: which one is asked, and what came of the ones before it. */
@Immutable
data class SignInUiState(
    /** Whether others are there already. */
    val isAdding: Boolean = false,
    /** The questions so far; none on the welcome. */
    val path: List<Step> = emptyList(),
    val email: String = "",
    val found: FoundServers? = null,
    val isBusy: Boolean = false,
    val failure: Failure? = null,
    /** The account it became. */
    val account: ULong? = null,
) {
    enum class Step { ADDRESS, PASSWORD, SERVERS, GETTING }

    enum class Field { EMAIL, PASSWORD, IMAP_HOST, IMAP_PORT, SMTP_HOST, SMTP_PORT }

    /** What to correct, and under which field it belongs; null for none in particular. */
    data class Failure(val field: Field?, val words: Words)

    val step: Step? get() = path.lastOrNull()

    /** A sign-in under way is waited for; looking an address up isn't. */
    val canGoBack: Boolean get() = !isBusy || step == Step.ADDRESS

    val domain: String get() = email.substringAfterLast('@')

    fun words(field: Field?): Words? = failure?.takeIf { it.field == field }?.words
}
