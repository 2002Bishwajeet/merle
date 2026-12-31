package email.merle.android.tabs

import androidx.compose.runtime.Immutable
import email.merle.android.data.Words
import email.merle.core.MailRule
import email.merle.core.Person
import email.merle.core.TabSettings

/** What a rule goes by. */
enum class RuleKind { FROM, SUBJECT, LIST }

/** One tab of the Inbox. */
@Immutable
data class TabUiState(
    val settings: TabSettings? = null,
    /** Who the rules are about that are about a person. */
    val people: Map<MailRule, Person> = emptyMap(),
    /** Why what is typed for a rule can't be one. */
    val refusals: Map<RuleKind, Words> = emptyMap(),
    /** How many conversations of the Inbox its rules take, with those being typed. */
    val belonging: ULong? = null,
)
