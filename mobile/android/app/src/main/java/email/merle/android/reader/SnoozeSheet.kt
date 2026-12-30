package email.merle.android.reader

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.android.design.BottomSheet
import email.merle.android.design.SheetItem
import email.merle.android.design.SheetItems
import email.merle.android.design.momentOf
import email.merle.android.design.weekdayAndTime
import email.merle.core.snoozeTimes
import java.time.Instant
import java.time.ZoneId
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

/** The times to put a conversation off until, and any other. [snooze] is told the time and how it shows. */
@Composable
fun SnoozeSheet(close: () -> Unit, snooze: (Instant, String) -> Unit) {
    var isPicking by rememberSaveable { mutableStateOf(false) }
    if (isPicking) return SnoozePicker(close, snooze)
    val times by produceState(emptyList()) { value = withContext(Dispatchers.Default) { snoozeTimes(ZoneId.systemDefault().id) } }
    BottomSheet(stringResource(R.string.snooze_until), close) {
        val offered = times.map { time ->
            val shown = momentOf(time.at)
            SheetItem(R.drawable.ic_alarm_clock, time.label, weekdayAndTime(time.at)) { snooze(time.at, shown) }
        }
        Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
            if (offered.isNotEmpty()) SheetItems(offered)
            SheetItems(listOf(SheetItem(R.drawable.ic_calendar, stringResource(R.string.pick_date_and_time)) { isPicking = true }))
        }
    }
}
