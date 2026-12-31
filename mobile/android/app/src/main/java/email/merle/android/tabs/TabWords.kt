package email.merle.android.tabs

import androidx.compose.runtime.Composable
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import email.merle.android.R
import email.merle.android.design.counted
import email.merle.core.MailRule
import email.merle.core.TabSettings

/** The first tab, which has what no other takes. */
const val PRIMARY = "primary"

val TabSettings.isPrimary get() = id == PRIMARY

/** What it takes: "Offers and newsletters", or of the user's own "2 senders, 2 words, a mailing list". */
val TabSettings.takes: String
    @Composable get() = when (id) {
        PRIMARY -> stringResource(R.string.takes_rest)
        "updates" -> stringResource(R.string.takes_updates)
        "promotions" -> stringResource(R.string.takes_promotions)
        "social" -> stringResource(R.string.takes_social)
        "forums" -> stringResource(R.string.takes_forums)
        else -> {
            val kinds = RuleKind.entries.map { kind -> kind.counted to rules.count { it.kind == kind } }.filter { it.second > 0 }
            if (kinds.isEmpty()) stringResource(R.string.takes_moved) else kinds.map { (id, count) -> pluralStringResource(id, count, count.counted) }.joinToString().replaceFirstChar(Char::uppercase)
        }
    }

private val RuleKind.counted
    get() = when (this) {
        RuleKind.FROM -> R.plurals.senders
        RuleKind.SUBJECT -> R.plurals.words
        RuleKind.LIST -> R.plurals.mailing_lists
    }

val MailRule.kind
    get() = when (this) {
        is MailRule.From -> RuleKind.FROM
        is MailRule.Subject -> RuleKind.SUBJECT
        is MailRule.List -> RuleKind.LIST
    }

/** The person's name where one is known, else what it goes by. */
val MailRule.words
    get() = when (this) {
        is MailRule.From -> name ?: address
        is MailRule.Subject -> words
        is MailRule.List -> list
    }

/** "5 messages in your Inbox belong here". */
@Composable
fun belonging(count: ULong): String =
    if (count == 0uL) stringResource(R.string.none_belong) else pluralStringResource(R.plurals.belonging, count.toInt(), count.counted)
