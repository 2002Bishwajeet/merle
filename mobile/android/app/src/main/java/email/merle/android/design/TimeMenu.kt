package email.merle.android.design

import androidx.annotation.DrawableRes
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.res.stringResource
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import email.merle.android.R
import email.merle.core.SnoozeTime
import email.merle.core.snoozeTimes
import java.time.Instant
import java.time.ZoneId
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

/** The usual times something can wait for, in a menu at what was tapped, and the way to any other. */
@Composable
fun TimeMenu(isOpen: Boolean, action: String, @DrawableRes icon: Int, close: () -> Unit, note: String? = null, choose: (Instant) -> Unit) {
    var isPicking by rememberSaveable { mutableStateOf(false) }
    var times by remember { mutableStateOf(emptyList<SnoozeTime>()) }
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    LaunchedEffect(lifecycle, isOpen) {
        // Some may have passed since.
        lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) { times = withContext(Dispatchers.Default) { snoozeTimes(ZoneId.systemDefault().id) } }
    }
    val usual = times.map { time -> SheetItem(icon, time.label, weekdayAndTime(time.at)) { choose(time.at) } }
    val own = SheetItem(R.drawable.ic_calendar, stringResource(R.string.pick_date_and_time)) { isPicking = true }
    ItemsMenu(isOpen, listOf(usual, listOf(own)), note = note, close = close)
    if (isPicking) {
        TimeOfOnesOwn(action, { isPicking = false }) {
            isPicking = false
            choose(it)
        }
    }
}

/** When to send a message, if not now. */
@Composable
fun SendLaterMenu(isOpen: Boolean, close: () -> Unit, choose: (Instant) -> Unit) =
    TimeMenu(isOpen, stringResource(R.string.send_later), R.drawable.ic_calendar_clock, close, stringResource(R.string.send_later_note), choose)
