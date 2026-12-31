package email.merle.android.list

import androidx.annotation.DrawableRes
import androidx.annotation.StringRes
import email.merle.android.R

/** What can be done with a row. A swipe can be set to any of them, and the bar for selected rows and TalkBack's actions have them all. */
enum class RowAction(@param:DrawableRes val icon: Int, @param:StringRes val label: Int) {
    ARCHIVE(R.drawable.ic_archive, R.string.archive),
    DELETE(R.drawable.ic_trash, R.string.delete),
    SNOOZE(R.drawable.ic_alarm_clock, R.string.snooze_now),
    MOVE(R.drawable.ic_folder_input, R.string.move_now),
    READ(R.drawable.ic_mail_open, R.string.mark_read),
    STAR(R.drawable.ic_star, R.string.star),
    NOTHING(R.drawable.ic_close, R.string.nothing),
}
