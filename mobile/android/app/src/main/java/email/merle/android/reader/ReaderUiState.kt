package email.merle.android.reader

import androidx.compose.runtime.Immutable
import email.merle.android.data.Words
import email.merle.android.list.Destinations
import email.merle.core.Conversation
import email.merle.core.Folder
import email.merle.core.MessageSummary
import email.merle.core.OpenedMessage
import email.merle.core.RemoteImages

/** A conversation being read: which of its emails are open, and what they say. */
@Immutable
data class ReaderUiState(
    /** Whether a search found it, which Back returns to. */
    val isFound: Boolean = false,
    val folder: Folder? = null,
    val conversation: Conversation? = null,
    val opened: Map<ULong, OpenedMessage> = emptyMap(),
    /** Those whose text is on its way. */
    val fetching: Set<ULong> = emptySet(),
    val showsAll: Boolean = false,
    /** Where the conversation can be moved. */
    val elsewhere: Destinations = Destinations(),
    /** The Inbox's tab it is in. */
    val tab: String? = null,
    /** [here] while it is folded. */
    val foldedHere: OpenedMessage? = null,
    /** The files being got, and those that couldn't be. */
    val files: Map<FileId, FileState> = emptyMap(),
    /** The files that are here for other apps, until those have them. */
    val ready: List<ReadyFile> = emptyList(),
    /** The emails whose invitation is being answered, or whose list is being left. */
    val answering: Set<ULong> = emptySet(),
    val failure: Words? = null,
) {
    sealed interface Part {
        data class Folded(val message: MessageSummary) : Part

        data class More(val count: Int) : Part

        data class Open(val message: OpenedMessage) : Part
    }

    /**
     * The emails from top to bottom. Of four or more folded ones above the first open one, only the first and the
     * last show.
     */
    val parts: List<Part>
        get() {
            val messages = conversation?.messages.orEmpty()
            val parts = messages.map { message -> opened[message.id]?.let(Part::Open) ?: Part.Folded(message) }
            val folded = parts.takeWhile { it is Part.Folded }.size
            if (showsAll || folded < 4 || folded == parts.size) return parts
            return listOf(parts.first(), Part.More(folded - 2)) + parts.drop(folded - 1)
        }

    val newest: OpenedMessage?
        get() = conversation?.messages?.lastOrNull()?.let { opened[it.id] }

    /** The newest email that is in the mailbox itself, not an answer in Sent. */
    val newestHere: MessageSummary?
        get() = conversation?.messages?.lastOrNull { it.folder == folder?.id }

    /** [newestHere] as it opens, which says what can be done with the conversation in this mailbox. */
    val here: OpenedMessage?
        get() = newestHere?.let { opened[it.id] } ?: foldedHere
}

val RemoteImages.areLoaded get() = this == RemoteImages.LOADED
