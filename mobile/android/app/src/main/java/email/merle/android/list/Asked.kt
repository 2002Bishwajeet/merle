package email.merle.android.list

import email.merle.core.Chosen

/** Conversations to snooze or to move, once a time or a place is chosen. */
data class Asked(val action: RowAction, val chosen: List<Chosen>)
