package email.merle.android.session

import android.content.Context
import email.merle.android.R
import email.merle.android.data.MailRepository
import email.merle.android.design.dayInSentence
import java.time.Instant

private const val REFUSED = "refused"

/** Since when the servers refuse the password they had, by account. */
suspend fun MailRepository.refusals(): Map<ULong, Instant> =
    preferences(REFUSED).entries.associate { (account, since) -> account.toULong() to Instant.ofEpochMilli(since.toLong()) }

suspend fun MailRepository.keepRefusals(refusals: Map<ULong, Instant>) =
    setPreferences(REFUSED, refusals.entries.associate { (account, since) -> "$account" to "${since.toEpochMilli()}" })

/**
 * "The server refused the password on Wednesday. Nothing new comes in until it's updated." It names the account where there
 * are others. Null while it isn't refused.
 */
fun SessionUiState.refusal(account: ULong, context: Context): String? {
    val day = dayInSentence(context, refusals[account] ?: return null)
    val email = accounts.firstOrNull { it.id == account }?.person?.email.takeIf { accounts.size > 1 }
    return if (email == null) context.getString(R.string.refused, day) else context.getString(R.string.refused_of, email, day)
}
