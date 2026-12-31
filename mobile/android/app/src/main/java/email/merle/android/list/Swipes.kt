package email.merle.android.list

import email.merle.android.data.MailRepository

private const val SWIPES = "swipe"
private const val LEADING = "leading"
private const val TRAILING = "trailing"

/** What a swipe over a row does, from its start to its end and the other way. */
data class Swipes(val leading: RowAction = RowAction.NOTHING, val trailing: RowAction = RowAction.ARCHIVE)

suspend fun MailRepository.swipes(): Swipes {
    val kept = preferences(SWIPES)
    fun action(way: String) = RowAction.entries.firstOrNull { it.name == kept[way] }
    val usual = Swipes()
    return Swipes(action(LEADING) ?: usual.leading, action(TRAILING) ?: usual.trailing)
}

suspend fun MailRepository.setSwipes(swipes: Swipes) = setPreferences(SWIPES, mapOf(LEADING to swipes.leading.name, TRAILING to swipes.trailing.name))
