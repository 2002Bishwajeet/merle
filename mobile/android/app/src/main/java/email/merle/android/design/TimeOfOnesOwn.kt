package email.merle.android.design

import android.text.format.DateFormat
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.DatePicker
import androidx.compose.material3.DatePickerDialog
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.SelectableDates
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TimeInput
import androidx.compose.material3.TimePicker
import androidx.compose.material3.TimePickerDialog
import androidx.compose.material3.TimePickerDialogDefaults
import androidx.compose.material3.rememberDatePickerState
import androidx.compose.material3.rememberTimePickerState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalWindowInfo
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import email.merle.android.R
import java.time.Instant
import java.time.LocalDate
import java.time.LocalTime
import java.time.ZoneId
import java.time.ZoneOffset

/** A day and then a time of one's own, neither of them past, and the [action] that is for. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun TimeOfOnesOwn(action: String, close: () -> Unit, choose: (Instant) -> Unit) {
    var hasDay by rememberSaveable { mutableStateOf(false) }
    val dates = rememberDatePickerState(LocalDate.now().plusDays(1).pickerMillis, selectableDates = FromToday)
    val times = rememberTimePickerState(8, 0, DateFormat.is24HourFormat(LocalContext.current))
    val day = dates.selectedDateMillis?.let { Instant.ofEpochMilli(it).atZone(ZoneOffset.UTC).toLocalDate() }
    if (!hasDay || day == null) {
        DatePickerDialog(
            onDismissRequest = close,
            confirmButton = { TextButton({ hasDay = true }, enabled = day != null) { Text(stringResource(R.string.next)) } },
            dismissButton = { TextButton(close) { Text(stringResource(R.string.cancel)) } },
        ) { DatePicker(dates, Modifier.verticalScroll(rememberScrollState())) }
        return
    }
    val picked = momentIn(ZoneId.systemDefault(), day, times.hour, times.minute)
    var now by remember(picked) { mutableStateOf(Instant.now()) }
    val isAhead = picked > now
    val isLow = LocalWindowInfo.current.containerDpSize.height < TimePickerDialogDefaults.MinHeightForTimePicker
    TimePickerDialog(
        onDismissRequest = close,
        confirmButton = {
            TextButton({
                now = Instant.now()
                if (picked > now) choose(picked)
            }, enabled = isAhead) { Text(action) }
        },
        title = { Text(momentOf(LocalContext.current, picked), Modifier.padding(bottom = 16.dp), style = MaterialTheme.typography.labelLarge) },
        dismissButton = { TextButton({ hasDay = false }) { Text(stringResource(R.string.back)) } },
    ) {
        Column(Modifier.verticalScroll(rememberScrollState())) {
            if (isLargeText || isLow) TimeInput(times) else TimePicker(times)
            if (!isAhead) {
                Text(
                    stringResource(R.string.time_has_passed),
                    Modifier.padding(top = 8.dp).semantics { liveRegion = LiveRegionMode.Polite },
                    style = MaterialTheme.typography.bodyMedium,
                )
            }
        }
    }
}

/** What the clock in [zone] shows as [hour] and [minute] on [day]. */
fun momentIn(zone: ZoneId, day: LocalDate, hour: Int, minute: Int): Instant = day.atTime(LocalTime.of(hour, minute)).atZone(zone).toInstant()

/** The picker's days start at midnight in UTC, wherever the phone is. */
private val LocalDate.pickerMillis get() = atStartOfDay(ZoneOffset.UTC).toInstant().toEpochMilli()

@OptIn(ExperimentalMaterial3Api::class)
private object FromToday : SelectableDates {
    override fun isSelectableDate(utcTimeMillis: Long) = utcTimeMillis >= LocalDate.now().pickerMillis

    override fun isSelectableYear(year: Int) = year >= LocalDate.now().year
}
