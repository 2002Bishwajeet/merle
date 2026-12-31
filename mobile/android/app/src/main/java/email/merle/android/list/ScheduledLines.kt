package email.merle.android.list

import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.android.data.Words
import email.merle.android.data.shown
import email.merle.android.design.timeHeading
import email.merle.core.Leaving
import email.merle.core.ScheduledGroup

/** What waits to be sent, under the time it goes out at, or what it waits for; [stopped] says why nothing goes out. */
fun LazyListScope.scheduledLines(groups: List<ScheduledGroup>, stopped: Words?, onAction: (MailListAction) -> Unit) {
    for (group in groups) {
        item("leaves ${(group.leaving as? Leaving.At)?.at ?: group.leaving.javaClass.name}") { LeavingHeading(group.leaving, stopped) }
        itemsIndexed(group.messages, { _, message -> "scheduled ${message.id}" }) { position, message ->
            ScheduledRow(
                message,
                group.leaving is Leaving.OnItsWay,
                ListItemDefaults.segmentedShapes(position, group.messages.size),
                Modifier.animateItem().padding(horizontal = 8.dp).padding(bottom = ListItemDefaults.SegmentedGap),
                onAction,
            )
        }
    }
}

@Composable
private fun LeavingHeading(leaving: Leaving, stopped: Words?) = Column {
    DayHeading(
        when (leaving) {
            is Leaving.At -> timeHeading(leaving.at)
            is Leaving.WhenOnline -> stringResource(R.string.when_online)
            is Leaving.OnItsWay -> stringResource(R.string.sending)
        },
    )
    if (leaving is Leaving.WhenOnline) {
        Text(
            stopped?.shown ?: stringResource(R.string.when_online_line),
            Modifier.padding(start = 24.dp, end = 24.dp, bottom = 8.dp),
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
}
