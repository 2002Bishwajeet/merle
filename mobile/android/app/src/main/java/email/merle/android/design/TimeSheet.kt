package email.merle.android.design

import androidx.annotation.DrawableRes
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import email.merle.android.R
import email.merle.android.data.Words
import email.merle.core.SnoozeTime
import email.merle.core.snoozeTimes
import java.time.Instant
import java.time.ZoneId
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

/** The usual times something can wait for, and any other. It stays open, and says why, when the time picked has passed. */
@Composable
fun TimeSheet(
    title: String,
    action: String,
    @DrawableRes icon: Int,
    close: () -> Unit,
    note: String? = null,
    toCome: () -> List<SnoozeTime> = { snoozeTimes(ZoneId.systemDefault().id) },
    choose: (Instant) -> Unit,
) {
    var isPicking by rememberSaveable { mutableStateOf(false) }
    if (isPicking) return TimeOfOnesOwn(action, close, choose)
    var refused by remember { mutableIntStateOf(0) }
    var times by remember { mutableStateOf(emptyList<SnoozeTime>()) }
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    LaunchedEffect(refused) {
        // Some may have passed while the app was away.
        lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) { times = withContext(Dispatchers.Default) { toCome() } }
    }
    val pick: (Instant) -> Unit = { time -> if (time > Instant.now()) choose(time) else refused++ }
    BottomSheet(title, close) {
        if (refused > 0) FailureLine(Words.Own(R.string.time_has_passed), Modifier.padding(start = 8.dp, end = 8.dp, bottom = 12.dp))
        Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
            if (times.isNotEmpty()) SheetItems(times.map { time -> SheetItem(icon, time.label, weekdayAndTime(time.at)) { pick(time.at) } })
            SheetItems(listOf(SheetItem(R.drawable.ic_calendar, stringResource(R.string.pick_date_and_time)) { isPicking = true }))
        }
        if (note != null) Text(note, Modifier.padding(start = 8.dp, top = 16.dp, end = 8.dp), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}

/** When to send a message, if not now. */
@Composable
fun SendLaterSheet(close: () -> Unit, choose: (Instant) -> Unit) {
    val title = stringResource(R.string.send_later)
    TimeSheet(title, title, R.drawable.ic_calendar_clock, close, stringResource(R.string.send_later_note), choose = choose)
}
