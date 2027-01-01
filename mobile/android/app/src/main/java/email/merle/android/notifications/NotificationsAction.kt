package email.merle.android.notifications

import email.merle.core.NotifyMail
import email.merle.core.NotifyShows

/** What can be done with the notifications. */
sealed interface NotificationsAction {
    data object Back : NotificationsAction

    data class Turn(val on: Boolean) : NotificationsAction

    data object OpenSystemSettings : NotificationsAction

    data class Show(val shows: NotifyShows) : NotificationsAction

    data class TellOf(val mail: NotifyMail, val account: ULong) : NotificationsAction

    data class SetQuietHours(val on: Boolean) : NotificationsAction

    /** In minutes since midnight. */
    data class SetQuietTimes(val from: UShort, val to: UShort) : NotificationsAction

    data class SetQuietWeekends(val on: Boolean) : NotificationsAction
}
