package email.merle.android.compose

import androidx.compose.runtime.Immutable
import email.merle.android.data.Words
import email.merle.core.Draft
import email.merle.core.DraftFile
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
    val files: List<DraftFile> = emptyList(),
    val state: DraftState? = null,
    /** Who the letters typed last may be the start of. */
    val suggestions: List<Suggestion> = emptyList(),
    /** What went wrong with the message itself: it wasn't sent, or can't be kept. */
    val failure: Words? = null,
    /** Why what was just asked for didn't happen, to tell once. */
    val problem: Words? = null,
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
