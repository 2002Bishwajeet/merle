package email.merle.android.data

import android.content.Intent
import email.merle.core.NoticeEmail

private const val ACCOUNT = "account"
private const val FOLDER = "folder"
private const val THREAD = "thread"
private const val MESSAGE = "message"

/** What a notification opens: its [email], or the Inbox of [account]. */
data class NoticeTarget(val account: ULong, val email: NoticeEmail? = null) {
    fun putInto(intent: Intent) {
        intent.putExtra(ACCOUNT, account.toLong())
        email?.let { intent.putExtra(FOLDER, it.folder.toLong()).putExtra(THREAD, it.thread.toLong()).putExtra(MESSAGE, it.message.toLong()) }
    }

    companion object {
        /** Null when [intent] isn't from a notification. */
        fun from(intent: Intent): NoticeTarget? {
            if (!intent.hasExtra(ACCOUNT)) return null
            val id = { name: String -> intent.getLongExtra(name, 0).toULong() }
            return NoticeTarget(id(ACCOUNT), if (intent.hasExtra(MESSAGE)) NoticeEmail(id(FOLDER), id(THREAD), id(MESSAGE)) else null)
        }
    }
}
