package email.merle.android.search

import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.android.design.timeOrDay
import email.merle.android.list.DayHeading
import email.merle.android.list.ThreadRow
import email.merle.core.FoundEmail
import email.merle.core.ThreadSummary

/** How many lines before the end the servers are asked for more. */
private const val NEAR_END = 10

/** What was found: the phone's, below it what the servers added, and at the end how far they are. */
@Composable
fun FoundEmails(found: Found, onAction: (SearchAction) -> Unit) {
    // Another search begins at the top.
    val scroll = rememberSaveable(found.text, found.isEverywhere, saver = LazyListState.Saver) { LazyListState() }
    val isNearEnd by remember(scroll) {
        derivedStateOf { scroll.layoutInfo.run { (visibleItemsInfo.lastOrNull()?.index ?: 0) >= totalItemsCount - NEAR_END } }
    }
    LaunchedEffect(isNearEnd, found.asking) { if (isNearEnd) onAction(SearchAction.AskMore) }
    LazyColumn(Modifier.fillMaxSize(), scroll, PaddingValues(bottom = 16.dp)) {
        item("count") { Count(found) }
        rows(found, found.here, 0, onAction)
        if (found.added.isNotEmpty()) item("from the server") { DayHeading(stringResource(R.string.from_server)) }
        rows(found, found.added, found.here.size, onAction)
        item("servers") { ServerNotice(found, onAction) }
    }
}

@Composable
private fun Count(found: Found) {
    val count = found.here.size
    // Said and not shown: a line more here would move the rows.
    val added = if (found.added.isEmpty()) null else pluralStringResource(R.plurals.found_on_server, found.added.size, found.added.size)
    val words = if (count == 0) stringResource(R.string.none_here) else pluralStringResource(R.plurals.found_here, count, count)
    val spoken = Modifier.semantics(mergeDescendants = true) {
        liveRegion = LiveRegionMode.Polite
        if (added != null) stateDescription = added
    }
    Column(spoken.padding(horizontal = 24.dp, vertical = 8.dp)) {
        Text(words, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
        if (found.anyWord) Text(stringResource(R.string.any_word), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}

/** The rows of [ids], the first of which is the one at [start]. */
private fun LazyListScope.rows(found: Found, ids: List<ULong>, start: Int, onAction: (SearchAction) -> Unit) = itemsIndexed(ids, { _, id -> id.toLong() }) { index, id ->
    val row = found.rows[id]
    LaunchedEffect(row == null, start + index) { if (row == null) onAction(SearchAction.Show(start + index)) }
    Column(Modifier.padding(start = 8.dp, end = 8.dp, bottom = ListItemDefaults.SegmentedGap)) {
        val note = if (row != null && row.opens == null) stringResource(R.string.not_here_yet) else null
        ThreadRow(row?.asThread, ListItemDefaults.segmentedShapes(index, ids.size), null, row?.date?.let { timeOrDay(it) }.orEmpty(), note) {
            if (row != null) onAction(SearchAction.Open(row))
        }
    }
}

private val FoundEmail.asThread: ThreadSummary
    get() = ThreadSummary(
        id = id,
        person = sender,
        subject = subject,
        date = date,
        snippet = snippet,
        encrypted = encrypted,
        messages = 1uL,
        unread = unread,
        starred = starred,
    )
