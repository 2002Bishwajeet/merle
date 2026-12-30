package email.merle.android.search

import email.merle.core.FoundEmail

/** What can be done on the search screen, but for typing. */
sealed interface SearchAction {
    /** Searches for what is typed as it is, which keeps it among the last searches. */
    data object Submit : SearchAction

    /** Empties the field. */
    data object Clear : SearchAction

    data class Choose(val isEverywhere: Boolean) : SearchAction

    /** Searches again for [text], one of the last searches. */
    data class Repeat(val text: String) : SearchAction

    data class Forget(val text: String) : SearchAction

    data object ForgetAll : SearchAction

    /** The row at [position] is on screen and isn't loaded. */
    data class Show(val position: Int) : SearchAction

    /** The end of the list is near. */
    data object AskMore : SearchAction

    /** Asks the servers again that couldn't be asked. */
    data object AskAgain : SearchAction

    data class Open(val email: FoundEmail) : SearchAction

    data object Back : SearchAction
}
