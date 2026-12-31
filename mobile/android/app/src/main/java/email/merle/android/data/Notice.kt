package email.merle.android.data

import email.merle.android.R
import email.merle.core.Undoable
import java.time.Duration
import java.time.Instant

/** What the app just did, and what Undo takes back where it can. */
class Notice(
    /** What is said, whatever the time. */
    val words: Words,
    val change: Undoable? = null,
    /** The message handed over to be sent that Undo opens again. */
    val draft: ULong? = null,
    /** When that goes out, unless Undo comes first. */
    val leaves: Instant? = null,
    /** The message that this is only news of. */
    val newsOf: ULong? = null,
    /** Whether a message being written is interrupted to say it. */
    val interrupts: Boolean = false,
    /** Whether it is only being done yet, and stays until it is. */
    val isWorking: Boolean = false,
) {
    fun canUndo(at: Instant): Boolean = change != null || (draft != null && (leaves == null || leaves > at))

    /** "Sending in 9 s". */
    fun wordsAt(time: Instant): Words =
        if (leaves == null || leaves <= time) words else Words.Own(R.string.sending_in, Words.Said("${Duration.between(time, leaves).seconds.coerceAtLeast(1)}"))
}

/** The message [draft] waits to be sent, and can be undone until it [leaves], if at all. */
fun sending(draft: ULong, leaves: Instant?) = Notice(Words.Own(R.string.sending), draft = draft.takeIf { leaves != null }, leaves = leaves)
