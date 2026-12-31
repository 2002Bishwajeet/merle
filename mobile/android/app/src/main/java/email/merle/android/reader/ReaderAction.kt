package email.merle.android.reader

import email.merle.android.data.SavedFile
import email.merle.core.AnswerKind
import email.merle.core.AttachedFile
import email.merle.core.InvitationAnswer
import email.merle.core.KeyDecision
import email.merle.core.ListAction
import email.merle.core.MessageSummary
import email.merle.core.OpenedMessage
import email.merle.core.SenderKey

/** What can be done in the reader. */
sealed interface ReaderAction {
    data class Open(val message: MessageSummary) : ReaderAction

    /** Gets the text of an email that isn't here yet. */
    data class GetText(val message: OpenedMessage) : ReaderAction

    data object ShowAll : ReaderAction

    data class LoadImages(val message: OpenedMessage) : ReaderAction

    data class AlwaysLoadImages(val message: OpenedMessage) : ReaderAction

    data class Decide(val key: SenderKey, val decision: KeyDecision) : ReaderAction

    data object Star : ReaderAction

    data class Answer(val kind: AnswerKind) : ReaderAction

    data object Back : ReaderAction

    /** Does [action] with the conversation, which the reader then leaves. */
    data class File(val action: ListAction) : ReaderAction

    data object MarkUnread : ReaderAction

    data class OpenFile(val message: OpenedMessage, val file: AttachedFile) : ReaderAction

    data class ShareFile(val message: OpenedMessage, val file: AttachedFile) : ReaderAction

    data class SaveFile(val message: OpenedMessage, val file: AttachedFile, val to: SavedFile) : ReaderAction

    data class StopFile(val message: OpenedMessage, val file: AttachedFile) : ReaderAction

    data class AnswerInvitation(val message: OpenedMessage, val answer: InvitationAnswer) : ReaderAction

    /** Leaves the list [message] came from, as its offer said it would. */
    data class Unsubscribe(val message: OpenedMessage) : ReaderAction

    data class Print(val message: OpenedMessage) : ReaderAction
}
