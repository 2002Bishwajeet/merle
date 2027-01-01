package email.merle.android.notifications

import android.text.format.DateFormat
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TimeInput
import androidx.compose.material3.TimePicker
import androidx.compose.material3.TimePickerDialog
import androidx.compose.material3.TimePickerDialogDefaults
import androidx.compose.material3.rememberTimePickerState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalWindowInfo
import androidx.compose.ui.res.stringResource
import email.merle.android.R
import email.merle.android.design.PageRow
import email.merle.android.design.isLargeText
import java.util.Date
import java.util.TimeZone

/** One end of the quiet hours, in [minutes] since midnight. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun QuietTimeRow(title: String, minutes: UShort, choose: (UShort) -> Unit) {
    var isOpen by rememberSaveable { mutableStateOf(false) }
    PageRow(title, Modifier.clickable { isOpen = true }, value = timeOfDay(minutes))
    if (!isOpen) return
    val times = rememberTimePickerState(minutes.toInt() / 60, minutes.toInt() % 60, DateFormat.is24HourFormat(LocalContext.current))
    val isLow = LocalWindowInfo.current.containerDpSize.height < TimePickerDialogDefaults.MinHeightForTimePicker
    TimePickerDialog(
        onDismissRequest = { isOpen = false },
        confirmButton = {
            TextButton({
                isOpen = false
                choose((times.hour * 60 + times.minute).toUShort())
            }) { Text(stringResource(R.string.set_time)) }
        },
        title = { Text(title) },
        dismissButton = { TextButton({ isOpen = false }) { Text(stringResource(R.string.cancel)) } },
    ) {
        Column(Modifier.verticalScroll(rememberScrollState())) { if (isLargeText || isLow) TimeInput(times) else TimePicker(times) }
    }
}

/** "08:00", as this phone writes it. */
@Composable
fun timeOfDay(minutes: UShort): String =
    DateFormat.getTimeFormat(LocalContext.current).apply { timeZone = TimeZone.getTimeZone("UTC") }.format(Date(minutes.toLong() * 60_000))
