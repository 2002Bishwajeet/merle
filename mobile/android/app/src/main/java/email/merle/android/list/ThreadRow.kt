package email.merle.android.list

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.ListItemShapes
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.SegmentedListItem
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.customActions
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.android.design.Avatar
import email.merle.android.design.Mark
import email.merle.android.design.isCompact
import email.merle.android.design.isLargeText
import email.merle.android.design.scaled
import email.merle.android.design.timeOf
import email.merle.core.ThreadSummary

/**
 * A conversation in the list, and [time] when it was written to last. [thread] is null until its row is loaded. A [note]
 * takes the place of its preview, and shows at any text size. [isSelected] is null while nothing is being selected.
 * [actions] are what TalkBack offers of what swiping and holding it do.
 */
@Composable
fun ThreadRow(
    thread: ThreadSummary?,
    shapes: ListItemShapes,
    time: String = thread?.date?.let { timeOf(it) }.orEmpty(),
    note: String? = null,
    isEnabled: Boolean = true,
    isSelected: Boolean? = null,
    hold: (() -> Unit)? = null,
    actions: List<CustomAccessibilityAction> = emptyList(),
    open: () -> Unit,
) {
    val isLarge = isLargeText
    val isCompact = MaterialTheme.isCompact
    val spoken = spokenOf(thread, time, note)
    SegmentedListItem(
        onClick = open,
        shapes = shapes,
        modifier = Modifier.fillMaxWidth().semantics {
            contentDescription = spoken
            if (isSelected != null) selected = isSelected
            if (actions.isNotEmpty()) customActions = actions
        },
        enabled = isEnabled,
        leadingContent = if (isLarge || isCompact) null else ({ Sender(thread, isSelected == true) }),
        verticalAlignment = Alignment.CenterVertically,
        onLongClick = hold,
        colors = if (isSelected == true) ListItemDefaults.segmentedColors(containerColor = MaterialTheme.colorScheme.secondaryContainer) else ListItemDefaults.segmentedColors(),
    ) {
        // The largest text has a line for each thing, and no avatar or preview.
        Box(Modifier.clearAndSetSemantics {}) {
            when {
                isLarge -> TallText(thread, time, note, isSelected == true, isCompact)
                isCompact -> OneLine(thread, time, note, isSelected == true)
                else -> ShortText(thread, time, note)
            }
        }
    }
}

/** What TalkBack says for a row. */
@Composable
private fun spokenOf(thread: ThreadSummary?, time: String, note: String?): String {
    if (thread == null) return stringResource(R.string.loading)
    val messages = thread.messages.toInt()
    return listOfNotNull(
        stringResource(R.string.unread).takeIf { thread.unread },
        thread.person.name,
        thread.shownSubject,
        note ?: thread.preview,
        time,
        if (messages > 1) pluralStringResource(R.plurals.messages, messages, messages) else null,
        stringResource(R.string.starred).takeIf { thread.starred },
    ).filter(String::isNotEmpty).joinToString(", ")
}

private val ThreadSummary.shownSubject: String @Composable get() = subject ?: stringResource(R.string.no_subject)
private val ThreadSummary.preview: String @Composable get() = if (encrypted) stringResource(R.string.encrypted_message) else snippet
private val ThreadSummary?.weight get() = if (this?.unread == true) FontWeight.SemiBold else FontWeight.Normal

@Composable
private fun Sender(thread: ThreadSummary?, isSelected: Boolean) = Box(contentAlignment = Alignment.CenterStart) {
    if (isSelected) {
        Box(Modifier.size(40.dp.scaled).background(MaterialTheme.colorScheme.primary, CircleShape), Alignment.Center) { Mark(R.drawable.ic_check, MaterialTheme.colorScheme.onPrimary) }
    } else if (thread == null) {
        Box(Modifier.size(40.dp.scaled).background(MaterialTheme.colorScheme.surfaceContainerHigh, CircleShape))
    } else {
        Avatar(thread.person)
    }
    if (thread?.unread == true) Box(Modifier.offset(x = (-12).dp).size(8.dp).background(MaterialTheme.colorScheme.primary, CircleShape))
}

/** Everything of a row on one line, the sender in a column of its own. */
@Composable
private fun OneLine(thread: ThreadSummary?, time: String, note: String?, isSelected: Boolean) = Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
    val colors = MaterialTheme.colorScheme
    Box(Modifier.size(16.dp), Alignment.Center) {
        if (isSelected) Mark(R.drawable.ic_check, colors.primary, size = 16.dp) else if (thread?.unread == true) Box(Modifier.size(8.dp).background(colors.primary, CircleShape))
    }
    Text(thread?.person?.name.orEmpty(), Modifier.weight(0.3f), style = MaterialTheme.typography.bodyMedium, fontWeight = thread.weight, maxLines = 1, overflow = TextOverflow.Ellipsis)
    Subject(thread, note, Modifier.weight(0.7f))
    if (thread?.starred == true) Mark(R.drawable.ic_star_fill, colors.onSurface, size = 14.dp)
    Text(time, style = MaterialTheme.typography.bodySmall, color = if (thread?.unread == true) colors.onSurface else colors.onSurfaceVariant)
}

/** The subject, and what fits of the preview or the [note]. */
@Composable
private fun Subject(thread: ThreadSummary?, note: String?, modifier: Modifier = Modifier) {
    val subject = thread?.shownSubject.orEmpty()
    val preview = note ?: thread?.preview.orEmpty()
    Text(
        buildAnnotatedString {
            withStyle(SpanStyle(fontWeight = thread.weight)) { append(subject) }
            withStyle(SpanStyle(MaterialTheme.colorScheme.onSurfaceVariant)) { append("  $preview") }
        },
        modifier,
        style = MaterialTheme.typography.bodyMedium,
        maxLines = 1,
        overflow = TextOverflow.Ellipsis,
    )
}

@Composable
private fun ShortText(thread: ThreadSummary?, time: String, note: String?) = Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
    val colors = MaterialTheme.colorScheme
    Row(verticalAlignment = Alignment.CenterVertically) {
        Row(Modifier.weight(1f), Arrangement.spacedBy(6.dp), Alignment.CenterVertically) {
            Text(
                thread?.person?.name.orEmpty(),
                Modifier.weight(1f, fill = false),
                style = MaterialTheme.typography.bodyLarge,
                fontWeight = thread.weight,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            if (thread != null && thread.messages > 1uL) {
                Text(thread.messages.toString(), style = MaterialTheme.typography.bodySmall, color = colors.onSurfaceVariant)
            }
        }
        if (thread?.starred == true) Mark(R.drawable.ic_star_fill, colors.onSurface, size = 14.dp, modifier = Modifier.padding(horizontal = 6.dp))
        Text(time, style = MaterialTheme.typography.bodySmall, color = if (thread?.unread == true) colors.onSurface else colors.onSurfaceVariant)
    }
    Subject(thread, note)
}

@Composable
private fun TallText(thread: ThreadSummary?, time: String, note: String?, isSelected: Boolean, isCompact: Boolean) = Column(Modifier.padding(vertical = if (isCompact) 0.dp else 4.dp), Arrangement.spacedBy(if (isCompact) 2.dp else 4.dp)) {
    val isUnread = thread?.unread == true
    Text(thread?.person?.name.orEmpty(), style = MaterialTheme.typography.bodyLarge, fontWeight = thread.weight, maxLines = 2, overflow = TextOverflow.Ellipsis)
    if (thread == null || time.isNotEmpty() || isUnread || thread.starred || isSelected) {
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
            if (isSelected) Mark(R.drawable.ic_circle_check, MaterialTheme.colorScheme.primary, size = 18.dp)
            if (isUnread) Box(Modifier.size(12.dp).background(MaterialTheme.colorScheme.primary, CircleShape))
            Text(time, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            if (thread?.starred == true) Mark(R.drawable.ic_star_fill, MaterialTheme.colorScheme.onSurface, size = 14.dp)
        }
    }
    Text(thread?.shownSubject.orEmpty(), style = MaterialTheme.typography.bodyMedium, fontWeight = thread.weight, maxLines = if (isCompact) 1 else 3, overflow = TextOverflow.Ellipsis)
    if (note != null) Text(note, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
}
