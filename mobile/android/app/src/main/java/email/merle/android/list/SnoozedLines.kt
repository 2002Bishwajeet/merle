package email.merle.android.list

import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.material3.ListItemDefaults
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import email.merle.android.data.shown
import email.merle.android.design.timeHeading
import java.time.temporal.ChronoUnit

/** What is snoozed, the soonest due first, under the minute it comes back at. */
fun LazyListScope.snoozedLines(state: MailListUiState, onAction: (MailListAction) -> Unit) {
    for ((until, its) in state.snoozed.groupBy { it.until.truncatedTo(ChronoUnit.MINUTES) }) {
        item("until $until") { DayHeading(timeHeading(until)) }
        itemsIndexed(its, { _, one -> one.chosen.key }) { position, one ->
            SnoozedRow(
                one,
                state.nameOf(one.folder).shown,
                ListItemDefaults.segmentedShapes(position, its.size),
                Modifier.animateItem().padding(horizontal = 8.dp).padding(bottom = ListItemDefaults.SegmentedGap),
                onAction,
            )
        }
    }
}
