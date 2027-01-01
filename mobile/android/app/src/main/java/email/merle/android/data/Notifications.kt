package email.merle.android.data

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.service.notification.StatusBarNotification
import email.merle.android.MainActivity
import email.merle.android.R
import email.merle.core.MailNotice
import email.merle.core.SyncNews

private const val CHANNEL = "mail"

/** Every notification has a tag of its own, and this number. */
private const val ID = 1

/**
 * The system's own notifications, one group for each account. A lock screen that keeps secrets shows only that mail came.
 */
open class Notifications(private val context: Context) {
    private val manager = context.getSystemService(NotificationManager::class.java)

    /** Whether the system shows any. */
    open val isAllowed: Boolean
        get() = manager.areNotificationsEnabled() && manager.getNotificationChannel(CHANNEL)?.importance != NotificationManager.IMPORTANCE_NONE

    fun show(notice: MailNotice) = show(notice.id.toString(), notice.title, notice.body, notice.sound, NoticeTarget(notice.account, notice.opens))

    /** Says what became of a message of [account] that was due while the app was closed, never which. */
    fun show(news: SyncNews, account: ULong) {
        val (draft, title, body) = when (news) {
            is SyncNews.Sent -> Triple(news.draft, R.string.notice_sent, null)
            is SyncNews.Queued -> Triple(news.draft, R.string.notice_waiting, R.string.notice_waiting_line)
            is SyncNews.NotSent -> Triple(news.draft, R.string.notice_not_sent, R.string.notice_not_sent_line)
            else -> return
        }
        show(tagOf(draft), context.getString(title), body?.let(context::getString).orEmpty(), sounds = false, NoticeTarget(account))
    }

    private fun show(tag: String, title: String, body: String, sounds: Boolean, target: NoticeTarget) {
        if (!isAllowed) return
        manager.createNotificationChannel(
            NotificationChannel(CHANNEL, context.getString(R.string.new_mail), NotificationManager.IMPORTANCE_DEFAULT).apply {
                setShowBadge(false)
                lockscreenVisibility = Notification.VISIBILITY_PRIVATE
            },
        )
        val group = groupOf(target.account)
        val notice = notice(target, tag).setContentTitle(title).setContentText(body).setStyle(Notification.BigTextStyle().bigText(body))
        if (!sounds) notice.setGroupAlertBehavior(Notification.GROUP_ALERT_SUMMARY)
        manager.notify(tag, ID, notice.build())
        val all = notice(NoticeTarget(target.account), group).setContentTitle(context.getString(R.string.new_mail)).setGroupSummary(true)
        manager.notify(group, ID, all.setGroupAlertBehavior(Notification.GROUP_ALERT_CHILDREN).build())
    }

    private fun notice(target: NoticeTarget, tag: String): Notification.Builder {
        val open = Intent(context, MainActivity::class.java)
            // Without it two notices would share what they open.
            .setData(Uri.fromParts("notice", tag, null))
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP or Intent.FLAG_ACTIVITY_SINGLE_TOP)
        target.putInto(open)
        val public = Notification.Builder(context, CHANNEL).setSmallIcon(R.drawable.ic_notice).setContentTitle(context.getString(R.string.new_mail))
        return Notification.Builder(context, CHANNEL)
            .setSmallIcon(R.drawable.ic_notice)
            .setColor(context.getColor(R.color.aegean))
            .setGroup(groupOf(target.account))
            .setVisibility(Notification.VISIBILITY_PRIVATE)
            .setPublicVersion(public.build())
            .setAutoCancel(true)
            .setContentIntent(PendingIntent.getActivity(context, 0, open, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT))
    }

    fun takeAway(ids: List<ULong>) = takeAway { it.tag in ids.map(ULong::toString) }

    /** What was said of the message [draft] no longer holds. */
    fun takeAwayNewsOf(draft: ULong) = takeAway { it.tag == tagOf(draft) }

    fun takeAwayAllOf(account: ULong) = takeAway { it.notification.group == groupOf(account) }

    private fun takeAway(isGone: (StatusBarNotification) -> Boolean) {
        val (gone, left) = manager.activeNotifications.partition(isGone)
        // A group's own notice would stay behind without them.
        val empty = gone.map { it.notification.group } - left.filter { it.tag != it.notification.group }.map { it.notification.group }.toSet()
        for (tag in gone.map { it.tag } + empty) manager.cancel(tag, ID)
    }

    /** One message has one notification, which says how it goes with it now. */
    private fun tagOf(draft: ULong) = "sending-$draft"

    private fun groupOf(account: ULong) = "account-$account"
}
