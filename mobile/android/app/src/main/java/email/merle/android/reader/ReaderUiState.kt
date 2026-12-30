package email.merle.android.reader

import androidx.compose.runtime.Immutable
import email.merle.core.Conversation
import email.merle.core.Folder
import email.merle.core.MailStore
import email.merle.core.MessageSummary
import email.merle.core.OpenedMessage
import email.merle.core.RemoteImages

/** A conversation being read: which of its emails are open, and what they say. */
@Immutable
data class ReaderUiState(
    val folder: Folder? = null,
    val conversation: Conversation? = null,
    val opened: Map<ULong, OpenedMessage> = emptyMap(),
    val showsAll: Boolean = false,
    val failure: String? = null,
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
}

private const val OPENS_AT_ONCE = 5

/** The emails a conversation opens with: the newest, and of the unread ones as many as fit in memory. */
fun opensWith(messages: List<MessageSummary>): List<MessageSummary> =
    messages.dropLast(1).filter(MessageSummary::unread).takeLast(OPENS_AT_ONCE - 1) + messages.takeLast(1)

/** Opens an email, which is then read. */
fun MailStore.read(message: MessageSummary): OpenedMessage {
    val shown = openMessage(message.id, false)
    if (message.unread) markRead(message.folder, message.id, true)
    return shown
}

val RemoteImages.areLoaded get() = this == RemoteImages.LOADED
