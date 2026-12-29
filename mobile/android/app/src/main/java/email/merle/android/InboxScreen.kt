package email.merle.android

import android.text.format.DateUtils
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import email.merle.core.ThreadSummary
import java.time.Instant

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun InboxScreen(state: InboxState, show: (Int) -> Unit) {
    Scaffold(topBar = { TopAppBar(title = { Text(stringResource(R.string.inbox)) }) }) { padding ->
        when (state) {
            InboxState.Opening -> Unit
            is InboxState.Failed -> Message(stringResource(R.string.cannot_open), state.reason, Modifier.padding(padding))
            is InboxState.Ready if state.ids.isEmpty() -> Message(stringResource(R.string.inbox_empty), null, Modifier.padding(padding))
            is InboxState.Ready -> LazyColumn(Modifier.fillMaxSize(), contentPadding = padding) {
                items(state.ids.size, key = { state.ids[it].toLong() }) { index ->
                    val row = state.row(index)
                    LaunchedEffect(index, row == null) { show(index) }
                    ThreadRow(row)
                }
            }
        }
    }
}

@Composable
private fun ThreadRow(thread: ThreadSummary?) {
    val colors = MaterialTheme.colorScheme
    val unread = thread?.unread == true
    val unreadText = stringResource(R.string.unread)
    Row(
        Modifier
            .fillMaxWidth()
            .semantics(mergeDescendants = true) { if (unread) stateDescription = unreadText }
            .padding(horizontal = 16.dp, vertical = 12.dp),
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Box(Modifier.padding(top = 8.dp).size(8.dp).background(if (unread) colors.primary else Color.Transparent, CircleShape))
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                Text(
                    thread?.sender.orEmpty(),
                    Modifier.weight(1f),
                    style = MaterialTheme.typography.bodyLarge,
                    fontWeight = if (unread) FontWeight.SemiBold else FontWeight.Normal,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                Text(thread?.date?.let { sentAt(it) }.orEmpty(), style = MaterialTheme.typography.bodySmall, color = colors.onSurfaceVariant)
            }
            Text(
                if (thread == null) "" else thread.subject ?: stringResource(R.string.no_subject),
                style = MaterialTheme.typography.bodyMedium,
                color = colors.onSurfaceVariant,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
            )
        }
    }
}

/** The time of a message sent today, the day of an older one. */
@Composable
private fun sentAt(date: Instant): String {
    val millis = date.toEpochMilli()
    val part = if (DateUtils.isToday(millis)) DateUtils.FORMAT_SHOW_TIME else DateUtils.FORMAT_SHOW_DATE or DateUtils.FORMAT_ABBREV_MONTH
    return DateUtils.formatDateTime(LocalContext.current, millis, part)
}

@Composable
private fun Message(title: String, detail: String?, modifier: Modifier) {
    Column(
        modifier.fillMaxSize().padding(32.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp, Alignment.CenterVertically),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Text(title, style = MaterialTheme.typography.titleMedium, textAlign = TextAlign.Center)
        if (detail != null) {
            Text(detail, color = MaterialTheme.colorScheme.onSurfaceVariant, textAlign = TextAlign.Center)
        }
    }
}
