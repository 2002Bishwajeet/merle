package email.merle.android.compose

import email.merle.android.data.PickedFile
import email.merle.android.data.Words
import email.merle.core.DraftFile
import email.merle.core.KeyDecision
import email.merle.core.Person
import email.merle.core.SenderKey
import java.time.Instant

/** What can be done to a message being written, besides typing. */
sealed interface ComposeAction {
    data class Add(val person: Person, val to: Recipients) : ComposeAction

    data class Remove(val person: Person, val from: Recipients) : ComposeAction

    /** The cursor left the field. */
    data class Leave(val field: Recipients) : ComposeAction

    /** Return was pressed on what is typed in the field. */
    data class Enter(val field: Recipients) : ComposeAction

    data class Attach(val files: List<PickedFile>) : ComposeAction

    data class Detach(val file: DraftFile) : ComposeAction

    data class Encrypt(val isOn: Boolean) : ComposeAction

    /** The sheet about encryption opened, which says who has a key. */
    data object CheckKeys : ComposeAction

    data class FindKey(val person: Person) : ComposeAction

    data class Decide(val key: SenderKey, val decision: KeyDecision) : ComposeAction

    /** Sends it now, or [at] a time. */
    data class Send(val at: Instant? = null) : ComposeAction

    data object SendAnyway : ComposeAction

    data object DontSend : ComposeAction

    data object Close : ComposeAction

    data object Discard : ComposeAction

    data class Tell(val problem: Words) : ComposeAction
}
