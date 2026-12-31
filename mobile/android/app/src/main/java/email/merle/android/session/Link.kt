package email.merle.android.session

import email.merle.android.data.Words

/** How the sync of an account with its mail server goes. */
sealed interface Link {
    data object Connecting : Link

    data class GettingMail(val stored: ULong, val total: ULong) : Link

    data object InStep : Link

    /** No connection; the sync tries again by itself. */
    data class Waiting(val reason: Words) : Link

    /** The server refused the password. */
    data class Refused(val reason: Words) : Link

    /** This phone no longer has the password. */
    data class NoPassword(val reason: Words) : Link

    data class Ended(val reason: Words) : Link
}

/** Why no new mail comes in, and none goes out by itself; null while it does. */
val Link.trouble: Words?
    get() = when (this) {
        is Link.Waiting -> reason
        is Link.Refused -> reason
        is Link.NoPassword -> reason
        is Link.Ended -> reason
        Link.Connecting, is Link.GettingMail, Link.InStep -> null
    }

/** Why no sync runs, so that nothing goes out either; null while one does. */
val Link.stopped: Words?
    get() = if (this is Link.Waiting) null else trouble
