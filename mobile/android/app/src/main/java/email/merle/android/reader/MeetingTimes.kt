package email.merle.android.reader

import android.content.Context
import android.text.format.DateUtils
import email.merle.core.MeetingTime
import java.time.LocalDateTime
import java.time.ZoneId
import java.time.ZoneOffset
import java.util.Formatter
import java.util.Locale

/**
 * When a meeting is, as the phone writes it: in [zone] where the moment is known, and else as the invitation says it.
 * One of whole days has no time.
 */
fun meetingTimes(context: Context, starts: MeetingTime, ends: MeetingTime?, zone: ZoneId = ZoneId.systemDefault()): String {
    val clock = if (starts is MeetingTime.At) zone.id else ZoneOffset.UTC.id
    val time = if (starts is MeetingTime.Day) 0 else DateUtils.FORMAT_SHOW_TIME
    val from = starts.millis
    // The two come in one kind, unless whoever wrote the invitation mixed them up.
    val to = ends?.takeIf { it::class == starts::class }?.millis ?: from
    return DateUtils.formatDateRange(context, Formatter(StringBuilder(), Locale.getDefault()), from, to, DateUtils.FORMAT_SHOW_WEEKDAY or DateUtils.FORMAT_SHOW_DATE or time, clock).toString()
}

private val MeetingTime.millis: Long
    get() = when (this) {
        is MeetingTime.At -> at.toEpochMilli()
        // Midday, as a range that ends at midnight leaves its last day out.
        is MeetingTime.Day -> millis(LocalDateTime.of(year.toInt(), month.toInt(), day.toInt(), 12, 0))
        is MeetingTime.Local -> millis(LocalDateTime.of(year.toInt(), month.toInt(), day.toInt(), hour.toInt(), minute.toInt()))
    }

private fun millis(shown: LocalDateTime) = shown.toInstant(ZoneOffset.UTC).toEpochMilli()
