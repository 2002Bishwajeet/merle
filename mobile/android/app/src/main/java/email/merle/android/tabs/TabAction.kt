package email.merle.android.tabs

import email.merle.core.MailRule

/** What can be done on the page of a tab. */
sealed interface TabAction {
    data object Back : TabAction

    data object Rename : TabAction

    data class Add(val kind: RuleKind) : TabAction

    data class Remove(val rule: MailRule) : TabAction

    data class Learn(val learns: Boolean) : TabAction

    data object ShowMail : TabAction

    data object Delete : TabAction
}
