package email.merle.android.compose

import androidx.compose.runtime.Immutable
import email.merle.android.data.Words
import email.merle.core.Draft
import email.merle.core.DraftState
import email.merle.core.Person
import email.merle.core.Recipient
import email.merle.core.Suggestion
import java.time.Instant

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
    /** It was to go out by itself, and doesn't any more. */
    val isTakenBack: Boolean = false,
    /** Who it goes to, and whether each has a key; read once the sheet that shows it is open. */
    val recipients: List<Recipient> = emptyList(),
    /** The addresses whose keys are being looked for online. */
    val searched: Set<String> = emptySet(),
    /** Why no key came of looking, by address. */
    val unfound: Map<String, Words> = emptyMap(),
    /** What is asked before it is sent as it is. */
    val question: String? = null,
    /** It is being handed over, which waits for its files. */
    val isSending: Boolean = false,
    val ending: Ending? = null,
) {
    sealed interface Ending {
        data object Sent : Ending

        /** The message [draft] goes out [at] that time. */
        data class Scheduled(val draft: ULong, val at: Instant) : Ending

        data object InDrafts : Ending

        data object Gone : Ending

        data class NotOpened(val reason: Words) : Ending
    }
}
