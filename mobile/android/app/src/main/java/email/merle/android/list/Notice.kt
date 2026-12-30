package email.merle.android.list

import email.merle.android.data.Words
import email.merle.core.Undoable

/** What the app just did, and the change to take back where there is one. */
class Notice(val words: Words, val change: Undoable? = null)
