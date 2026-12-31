package email.merle.android.account

import email.merle.android.R
import email.merle.android.data.Words
import email.merle.core.AccountRemoval

/** What goes for good with the account, and what stays. */
val AccountRemoval.words: List<Words>
    get() = listOfNotNull(
        Words.Own(R.string.removal_line),
        Words.Counted(R.plurals.removal_drafts, drafts.toInt()).takeIf { drafts > 0u },
        Words.Counted(R.plurals.removal_to_send, toSend.toInt()).takeIf { toSend > 0u },
    )
