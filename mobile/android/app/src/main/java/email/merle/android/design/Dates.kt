package email.merle.android.design

import android.content.Context
import android.text.format.DateUtils
import androidx.compose.runtime.Composable
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import email.merle.android.R
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId
import java.time.temporal.ChronoUnit

// Dates, in the phone's own language and clock.

/** "Today", "Yesterday", "Tomorrow", "Tuesday 8 December", and with the year outside this one. */
@Composable
fun dayHeading(day: LocalDate): String = when (day) {
    LocalDate.now() -> stringResource(R.string.today)
    LocalDate.now().minusDays(1) -> stringResource(R.string.yesterday)
    LocalDate.now().plusDays(1) -> stringResource(R.string.tomorrow)
    else -> formatted(day.atTime(12, 0).atZone(ZoneId.systemDefault()).toInstant(), DateUtils.FORMAT_SHOW_WEEKDAY or DateUtils.FORMAT_SHOW_DATE)
}

/** "Tomorrow, 08:00". */
@Composable
fun timeHeading(time: Instant): String = stringResource(R.string.date_and_time, dayHeading(time.atZone(ZoneId.systemDefault()).toLocalDate()), timeOf(time))

/** "08:49". */
@Composable
fun timeOf(date: Instant): String = formatted(date, DateUtils.FORMAT_SHOW_TIME)

/** "Today", "Yesterday", "19 Dec". */
@Composable
fun shortDay(date: Instant): String {
    val day = date.atZone(ZoneId.systemDefault()).toLocalDate()
    return if (day >= LocalDate.now().minusDays(1)) dayHeading(day) else formatted(date, DateUtils.FORMAT_SHOW_DATE or DateUtils.FORMAT_ABBREV_MONTH)
}

/** Its time while that is today, and then its day. */
@Composable
fun timeOrDay(date: Instant): String = if (date.isToday) timeOf(date) else shortDay(date)

val Instant.isToday get() = atZone(ZoneId.systemDefault()).toLocalDate() == LocalDate.now()

/** "3 December". */
@Composable
fun longDay(date: Instant): String = formatted(date, DateUtils.FORMAT_SHOW_DATE)

/** "Friday, 08:00", or only "12:00" today. */
@Composable
fun weekdayAndTime(date: Instant): String = if (date.isToday) timeOf(date) else formatted(date, DateUtils.FORMAT_SHOW_WEEKDAY or DateUtils.FORMAT_SHOW_TIME)

/** "today", "yesterday", "on Wednesday", "on 19 December". */
fun dayInSentence(context: Context, date: Instant): String {
    val day = date.atZone(ZoneId.systemDefault()).toLocalDate()
    return when (ChronoUnit.DAYS.between(day, LocalDate.now())) {
        0L -> context.getString(R.string.in_sentence_today)
        1L -> context.getString(R.string.in_sentence_yesterday)
        in 2L..6L -> context.getString(R.string.on_day, formatted(context, date, DateUtils.FORMAT_SHOW_WEEKDAY))
        else -> context.getString(R.string.on_day, formatted(context, date, DateUtils.FORMAT_SHOW_DATE))
    }
}

/** "Friday 1 January, 08:00", or only "12:00" today. */
fun momentOf(context: Context, date: Instant): String =
    if (date.isToday) formatted(context, date, DateUtils.FORMAT_SHOW_TIME) else formatted(context, date, DateUtils.FORMAT_SHOW_WEEKDAY or DateUtils.FORMAT_SHOW_DATE or DateUtils.FORMAT_SHOW_TIME)

/** "Friday 1 January 2027, 08:00", which means the same on any day it is read. */
fun fullMoment(context: Context, date: Instant): String =
    formatted(context, date, DateUtils.FORMAT_SHOW_WEEKDAY or DateUtils.FORMAT_SHOW_DATE or DateUtils.FORMAT_SHOW_YEAR or DateUtils.FORMAT_SHOW_TIME)

@Composable
private fun formatted(date: Instant, flags: Int): String = formatted(LocalContext.current, date, flags)

private fun formatted(context: Context, date: Instant, flags: Int): String = DateUtils.formatDateTime(context, date.toEpochMilli(), flags)
