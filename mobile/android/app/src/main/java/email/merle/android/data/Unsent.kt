package email.merle.android.data

/** The message [draft] that came back, and why. */
data class Unsent(val draft: ULong, val reason: String)
