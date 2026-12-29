package email.merle.android

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.FloatingActionButton
import androidx.compose.material3.FloatingActionButtonDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.SwipeToDismissBox
import androidx.compose.material3.SwipeToDismissBoxDefaults
import androidx.compose.material3.SwipeToDismissBoxState
import androidx.compose.material3.SwipeToDismissBoxValue
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.BlendMode
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.CompositingStrategy
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.customActions
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import email.merle.core.Folder
import email.merle.core.FolderRole
import email.merle.core.InboxTab
import email.merle.core.ThreadSummary
import java.time.LocalDate
import java.time.ZoneId
import kotlinx.coroutines.delay

/** A mailbox: its name, the Inbox's tabs, and its conversations by day. */
@Composable
fun MailListScreen(state: ListState, mail: Mail, scroll: LazyListState) {
    var choosesMailbox by rememberSaveable { mutableStateOf(false) }
    val folder = state.folder
    if (state.isOpening) return
    if (state.failure != null || folder == null) {
        Column(Modifier.statusBarsPadding().padding(24.dp), Arrangement.spacedBy(8.dp)) {
            Text(stringResource(R.string.cannot_open), style = MaterialTheme.typography.titleLarge, color = Merle.colors.ink)
            Text(state.failure.orEmpty(), style = MaterialTheme.typography.bodyMedium, color = Merle.colors.mute)
        }
        return
    }
    val top = @Composable { Heading(state, folder, mail) { choosesMailbox = true } }
    LaunchedEffect(folder.id, state.tab) { if (!scroll.isScrollInProgress) scroll.scrollToItem(0) }
    Box(Modifier.fillMaxSize().statusBarsPadding()) {
        Column {
            // The largest text needs the whole screen, so there the heading scrolls away with the list.
            if (!isLargeText) top()
            val scrollsHeading = isLargeText
            LazyColumn(Modifier.fillMaxSize(), scroll, PaddingValues(bottom = 136.dp)) {
                if (scrollsHeading) item(key = "heading") { top() }
                if (state.lines.isEmpty()) item(key = "quiet") { Quiet(folder, state.folders.any { it.role == FolderRole.ARCHIVE }) }
                items(state.lines.size, key = { state.lines[it].key }, contentType = { state.lines[it] is Line.Day }) { position ->
                    when (val line = state.lines[position]) {
                        is Line.Day -> Text(
                            dayHeading(line.date),
                            Modifier.padding(start = 24.dp, top = 6.dp, end = 24.dp, bottom = 4.dp).semantics { heading() },
                            style = MaterialTheme.typography.bodySmall,
                            fontWeight = FontWeight.Medium,
                            color = Merle.colors.mute,
                        )
                        is Line.Thread -> {
                            val row = state.rows[line.id]
                            LaunchedEffect(row == null) { mail.show(position) }
                            Swipeable(folder.canArchive, { mail.archive(line.id) }, Modifier.animateItem()) {
                                ThreadRow(row, if (folder.canArchive) ({ mail.archive(line.id) }) else null) { mail.open(line.id) }
                            }
                        }
                    }
                }
            }
        }
        val compose = stringResource(R.string.compose)
        val notBuilt = stringResource(R.string.not_built, compose)
        FloatingActionButton(
            { mail.say(notBuilt) },
            Modifier.align(Alignment.BottomEnd).navigationBarsPadding().padding(24.dp),
            shape = RoundedCornerShape(16.dp),
            containerColor = Merle.colors.cta,
            contentColor = Merle.colors.ctaInk,
            elevation = FloatingActionButtonDefaults.elevation(4.dp),
        ) { Icon(painterResource(R.drawable.ic_square_pen), compose, Modifier.size(24.dp)) }
    }
    if (choosesMailbox) MailboxesSheet(state, { choosesMailbox = false }, mail::choose)
}

private val Line.key: Any
    get() = when (this) {
        is Line.Day -> date.toString()
        is Line.Thread -> id.toLong()
    }

@Composable
private fun Heading(state: ListState, folder: Folder, mail: Mail, chooseMailbox: () -> Unit) {
    val colors = Merle.colors
    val search = stringResource(R.string.not_built, stringResource(R.string.search))
    Column(Modifier.padding(bottom = 8.dp)) {
        Row(Modifier.padding(start = 24.dp, top = 8.dp, end = 24.dp, bottom = 4.dp), Arrangement.spacedBy(14.dp), Alignment.CenterVertically) {
            Row(
                Modifier.weight(1f).heightIn(min = 48.dp).clip(CircleShape).background(colors.field)
                    .clickable(role = Role.Button) { mail.say(search) }.padding(horizontal = 16.dp),
                Arrangement.spacedBy(12.dp),
                Alignment.CenterVertically,
            ) {
                Mark(R.drawable.ic_search, colors.mute, 20.dp)
                Text(stringResource(R.string.search_mail), style = MaterialTheme.typography.bodyLarge, color = colors.mute, maxLines = 1)
            }
            state.account?.let { Avatar(it.person, 36.dp) }
        }
        Row(
            Modifier.padding(start = 16.dp, top = 4.dp).heightIn(min = 48.dp).clip(RoundedCornerShape(12.dp))
                .clickable(onClickLabel = stringResource(R.string.choose_mailbox), role = Role.Button, onClick = chooseMailbox)
                .padding(horizontal = 8.dp),
            Arrangement.spacedBy(6.dp),
            Alignment.CenterVertically,
        ) {
            Text(folder.title, Modifier.semantics { heading() }, style = MaterialTheme.typography.headlineSmall, color = colors.ink)
            Mark(R.drawable.ic_chevron_down, colors.mute, 20.dp, Modifier.padding(top = 4.dp))
        }
        Text(status(folder), Modifier.padding(horizontal = 24.dp).offset(y = (-6).dp), style = MaterialTheme.typography.bodyMedium, color = colors.mute)
        if (folder.role == FolderRole.INBOX && state.tabs.size > 1) TabStrip(state.tabs, state.tab, mail::choose)
    }
}

@Composable
private fun status(folder: Folder): String {
    val unread = if (folder.unread == 0uL) stringResource(R.string.all_read) else stringResource(R.string.unread_count, folder.unread.toString())
    val updated = folder.updated ?: return unread
    val isToday = updated.atZone(ZoneId.systemDefault()).toLocalDate() == LocalDate.now()
    return stringResource(R.string.updated, unread, if (isToday) timeOf(updated) else shortDay(updated))
}

@Composable
fun TabStrip(tabs: List<InboxTab>, selected: InboxTab?, choose: (InboxTab) -> Unit) {
    val colors = Merle.colors
    Row(
        Modifier.fillMaxWidth()
            .graphicsLayer(compositingStrategy = CompositingStrategy.Offscreen)
            .drawWithContent {
                drawContent()
                val fade = 48.dp.toPx()
                drawRect(
                    Brush.horizontalGradient(listOf(Color.Black, Color.Transparent), size.width - fade, size.width),
                    Offset(size.width - fade, 0f),
                    Size(fade, size.height),
                    blendMode = BlendMode.DstIn,
                )
            }
            .horizontalScroll(rememberScrollState())
            .padding(horizontal = 12.dp),
    ) {
        for (tab in tabs) {
            val isSelected = tab == selected
            Box(
                Modifier.heightIn(min = 48.dp).selectable(isSelected, role = Role.Tab) { choose(tab) }.padding(horizontal = 12.dp)
                    .drawBehind { if (isSelected) drawRect(colors.cta, Offset(0f, size.height - 2.dp.toPx()), Size(size.width, 2.dp.toPx())) },
                Alignment.Center,
            ) {
                Text(
                    tab.name,
                    style = MaterialTheme.typography.bodyMedium,
                    fontWeight = if (isSelected) FontWeight.SemiBold else FontWeight.Medium,
                    color = if (isSelected) colors.ink else colors.mute,
                )
            }
        }
    }
}

/** A row that archives when it is swiped away. */
@Composable
private fun Swipeable(isOn: Boolean, archive: () -> Unit, modifier: Modifier, content: @Composable () -> Unit) {
    // Not rememberSwipeToDismissBoxState, which is saved: a row brought back by Undo would be swiped away still, and
    // archived again.
    val threshold = SwipeToDismissBoxDefaults.positionalThreshold
    val swipe = remember { SwipeToDismissBoxState(SwipeToDismissBoxValue.Settled, threshold) }
    LaunchedEffect(swipe.settledValue) {
        if (swipe.settledValue != SwipeToDismissBoxValue.EndToStart) return@LaunchedEffect
        archive()
        // The row is gone by then, unless it couldn't be archived.
        delay(1_000)
        swipe.reset()
    }
    SwipeToDismissBox(
        swipe,
        backgroundContent = {
            Box(Modifier.fillMaxSize().padding(horizontal = 4.dp).background(Merle.colors.selected, RoundedCornerShape(12.dp)), Alignment.CenterEnd) {
                Mark(R.drawable.ic_archive, Merle.colors.cta, modifier = Modifier.padding(end = 20.dp))
            }
        },
        modifier = modifier,
        enableDismissFromStartToEnd = false,
        gesturesEnabled = isOn,
    ) { Box(Modifier.background(Merle.colors.frame)) { content() } }
}

@Composable
fun ThreadRow(thread: ThreadSummary?, archive: (() -> Unit)?, open: () -> Unit) {
    val colors = Merle.colors
    val unread = thread?.unread == true
    val weight = if (unread) FontWeight.SemiBold else FontWeight.Normal
    val time = thread?.date?.let { timeOf(it) }.orEmpty()
    val subject = thread?.subject ?: if (thread == null) "" else stringResource(R.string.no_subject)
    val preview = if (thread?.encrypted == true) stringResource(R.string.encrypted_message) else thread?.snippet.orEmpty()
    val spoken = listOfNotNull(
        stringResource(R.string.unread).takeIf { unread },
        thread?.person?.name,
        subject,
        preview,
        time,
        thread?.messages?.takeIf { it > 1uL }?.toInt()?.let { pluralStringResource(R.plurals.messages, it, it) },
        stringResource(R.string.starred).takeIf { thread?.starred == true },
    ).filter(String::isNotEmpty).joinToString(", ")
    val archiveLabel = stringResource(R.string.archive)
    val isLarge = isLargeText
    Box(
        Modifier.fillMaxWidth().heightIn(min = 72.dp).padding(horizontal = 4.dp).clip(RoundedCornerShape(12.dp))
            .clickable(role = Role.Button, onClick = open)
            .semantics(mergeDescendants = true) {
                contentDescription = spoken
                if (archive != null) customActions = listOf(CustomAccessibilityAction(archiveLabel) { archive(); true })
            },
        Alignment.CenterStart,
    ) {
        if (unread) Box(Modifier.align(Alignment.TopStart).padding(start = 4.dp, top = 32.dp).size(8.dp).background(colors.cta, CircleShape))
        val name = @Composable { modifier: Modifier ->
            Text(thread?.person?.name.orEmpty(), modifier, colors.ink, fontWeight = weight, maxLines = if (isLarge) 2 else 1, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.bodyLarge)
        }
        val sentAt = @Composable {
            Text(time, color = if (unread) colors.ink else colors.mute, style = MaterialTheme.typography.bodySmall, maxLines = 1)
        }
        if (isLarge) {
            // The largest text has a line for each thing, and no avatar or preview.
            Column(Modifier.clearAndSetSemantics {}.padding(horizontal = 20.dp, vertical = 12.dp), Arrangement.spacedBy(4.dp)) {
                name(Modifier)
                sentAt()
                Text(subject, color = colors.ink, fontWeight = weight, maxLines = 3, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.bodyMedium)
            }
        } else {
            Row(Modifier.clearAndSetSemantics {}.padding(horizontal = 20.dp), Arrangement.spacedBy(12.dp), Alignment.CenterVertically) {
                if (thread != null) Avatar(thread.person) else Box(Modifier.size(40.dp).background(colors.field, CircleShape))
                Column(Modifier.weight(1f), Arrangement.spacedBy(2.dp)) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Row(Modifier.weight(1f), Arrangement.spacedBy(6.dp), Alignment.CenterVertically) {
                            name(Modifier.weight(1f, fill = false))
                            if (thread != null && thread.messages > 1uL) {
                                Text(thread.messages.toString(), color = colors.mute, style = MaterialTheme.typography.bodySmall)
                            }
                        }
                        if (thread?.starred == true) Mark(R.drawable.ic_star_fill, colors.ink, 14.dp, Modifier.padding(horizontal = 6.dp))
                        sentAt()
                    }
                    Text(
                        buildAnnotatedString {
                            withStyle(SpanStyle(fontWeight = weight)) { append(subject) }
                            withStyle(SpanStyle(colors.mute)) { append("  $preview") }
                        },
                        color = colors.ink,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        style = MaterialTheme.typography.bodyMedium,
                    )
                }
            }
        }
    }
}

/** A mailbox with nothing in it, in the desktop's words and with its etching (crates/app/src/quiet.rs). */
@Composable
private fun Quiet(folder: Folder, keepsMail: Boolean) {
    val (headline, line, etching) = when (folder.role) {
        FolderRole.INBOX -> Triple(R.string.quiet_inbox, R.string.quiet_inbox_kept.takeIf { keepsMail }, "birds")
        FolderRole.SENT -> Triple(R.string.quiet_sent, R.string.quiet_sent_line, "arch")
        FolderRole.DRAFTS -> Triple(R.string.quiet_drafts, R.string.quiet_drafts_line, "tracery")
        FolderRole.ARCHIVE -> Triple(R.string.quiet_archive, R.string.quiet_archive_line, "towers")
        FolderRole.JUNK -> Triple(R.string.quiet_junk, R.string.quiet_junk_line, "stryge")
        FolderRole.TRASH -> Triple(R.string.quiet_trash, R.string.quiet_trash_line, "smoke")
        FolderRole.OTHER -> Triple(R.string.quiet_other, null, null)
    }
    Column(Modifier.padding(top = 24.dp)) {
        Text(
            if (folder.role == FolderRole.OTHER) stringResource(headline, folder.name) else stringResource(headline),
            Modifier.padding(horizontal = 24.dp).semantics { heading() },
            style = MaterialTheme.typography.titleLarge,
            color = Merle.colors.ink,
        )
        line?.let {
            Text(stringResource(it), Modifier.padding(horizontal = 24.dp, vertical = 8.dp), style = MaterialTheme.typography.bodyMedium, color = Merle.colors.mute)
        }
        when (etching) {
            null -> Unit
            "birds" -> Etching(etching, Modifier.fillMaxWidth().padding(top = 96.dp))
            else -> Etching(etching, Modifier.align(Alignment.End).padding(top = 40.dp, end = 24.dp).widthIn(max = 220.dp).height(320.dp))
        }
    }
}

private val order =
    listOf(FolderRole.INBOX, FolderRole.SENT, FolderRole.DRAFTS, FolderRole.ARCHIVE, FolderRole.JUNK, FolderRole.TRASH, FolderRole.OTHER)

@Composable
private fun MailboxesSheet(state: ListState, close: () -> Unit, choose: (Folder) -> Unit) = BottomSheet(stringResource(R.string.mailboxes), close) {
    val colors = Merle.colors
    // The desktop's order; the user's own folders come last, as the store has them.
    for (folder in state.folders.sortedBy { order.indexOf(it.role) }) {
        val isSelected = folder.id == state.folder?.id
        val unread = stringResource(R.string.unread_count, folder.unread.toString())
        Row(
            Modifier.fillMaxWidth().heightIn(min = 48.dp).clip(RoundedCornerShape(12.dp))
                .background(if (isSelected) colors.selected else Color.Transparent)
                .selectable(isSelected, role = Role.Button) {
                    choose(folder)
                    close()
                }
                .padding(horizontal = 12.dp, vertical = 8.dp),
            Arrangement.spacedBy(16.dp),
            Alignment.CenterVertically,
        ) {
            Mark(folder.icon, if (isSelected) colors.cta else colors.mute)
            Text(folder.title, Modifier.weight(1f), style = MaterialTheme.typography.bodyLarge, fontWeight = if (isSelected) FontWeight.SemiBold else FontWeight.Normal)
            if (folder.unread > 0uL) {
                Text(
                    folder.unread.toString(),
                    Modifier.semantics { contentDescription = unread },
                    style = MaterialTheme.typography.bodyMedium,
                    color = if (isSelected) colors.ink else colors.mute,
                )
            }
        }
    }
}

val Folder.canArchive get() = role !in setOf(FolderRole.ARCHIVE, FolderRole.TRASH, FolderRole.JUNK, FolderRole.DRAFTS)
val Folder.canTrash get() = role != FolderRole.TRASH

val Folder.title: String
    @Composable get() = when (role) {
        FolderRole.INBOX -> stringResource(R.string.inbox)
        FolderRole.SENT -> stringResource(R.string.sent)
        FolderRole.DRAFTS -> stringResource(R.string.drafts)
        FolderRole.TRASH -> stringResource(R.string.trash)
        FolderRole.ARCHIVE -> stringResource(R.string.archive_folder)
        FolderRole.JUNK -> stringResource(R.string.junk)
        FolderRole.OTHER -> name
    }

private val Folder.icon: Int
    get() = when (role) {
        FolderRole.INBOX -> R.drawable.ic_inbox
        FolderRole.SENT -> R.drawable.ic_send
        FolderRole.DRAFTS -> R.drawable.ic_file_pen
        FolderRole.TRASH -> R.drawable.ic_trash
        FolderRole.ARCHIVE -> R.drawable.ic_archive
        FolderRole.JUNK -> R.drawable.ic_octagon_alert
        FolderRole.OTHER -> R.drawable.ic_folder
    }
