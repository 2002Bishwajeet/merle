package email.merle.android.reader

import email.merle.core.AnswerKind
import email.merle.core.KeyDecision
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

    data object Archive : ReaderAction

    data object Trash : ReaderAction

    data object MarkUnread : ReaderAction
}
