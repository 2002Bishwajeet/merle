package email.merle.android.compose

import androidx.compose.runtime.Immutable
import email.merle.android.data.Words
import email.merle.core.Draft
import email.merle.core.DraftState
import email.merle.core.Person
import email.merle.core.Suggestion

/** Where a message can go to. */
enum class Recipients { To, Cc, Bcc }

/** A message being written, but for what is typed in its fields. */
@Immutable
data class ComposeUiState(
    /** The message as it was when it opened; null until then. */
    val draft: Draft? = null,
    val people: Map<Recipients, List<Person>> = emptyMap(),
    val state: DraftState? = null,
    /** How many files are on their way into the message. */
    val attaching: Int = 0,
    /** Who the letters typed last may be the start of. */
    val suggestions: List<Suggestion> = emptyList(),
    /** Those letters are an address already, so Return takes them as they are. */
    val isWhole: Boolean = false,
    /** What went wrong with the message itself: it wasn't sent, or can't be kept. */
    val failure: Words? = null,
    /** Whether to send it as it is was asked. */
    val asks: Boolean = false,
    val ending: Ending? = null,
) {
    sealed interface Ending {
        data object Sent : Ending

        data object InDrafts : Ending

        data object Gone : Ending

        data class NotOpened(val reason: Words) : Ending
    }
}
