package email.merle.android.list

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.calculateEndPadding
import androidx.compose.foundation.layout.calculateStartPadding
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ExtendedFloatingActionButton
import androidx.compose.material3.Icon
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import email.merle.android.R
import email.merle.android.data.Unsent
import email.merle.android.design.Choices
import email.merle.android.design.dayHeading
import email.merle.android.design.momentOf
import email.merle.android.session.Link
import email.merle.android.session.SessionViewModel
import email.merle.android.session.trouble
import email.merle.android.signin.SignInAgainSheet
import email.merle.core.FolderRole

@Composable
fun MailListScreen(viewModel: MailListViewModel, session: SessionViewModel, go: (MailListAction.Go) -> Unit) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    val signedIn by session.uiState.collectAsStateWithLifecycle()
    val unsent by viewModel.unsent.collectAsStateWithLifecycle()
    val context = LocalContext.current
    MailListContent(state, signedIn.link, unsent) { action ->
        when (action) {
            is MailListAction.ChooseFolder -> viewModel.choose(action.folder)
            MailListAction.OpenScheduled -> viewModel.openScheduled()
            is MailListAction.ChooseTab -> viewModel.choose(action.tab)
            is MailListAction.Show -> viewModel.show(action.position)
            is MailListAction.Go -> go(action)
            is MailListAction.Archive -> viewModel.archive(action.thread, action.folder)
            is MailListAction.SendNow -> viewModel.sendNow(action.draft)
            is MailListAction.Reschedule -> viewModel.reschedule(action.draft, action.at, momentOf(context, action.at))
            is MailListAction.DeleteScheduled -> viewModel.deleteScheduled(action.draft)
            MailListAction.CheckNow -> {
                viewModel.showChecking()
                session.checkNow()
            }
            MailListAction.SignInAgain -> session.askToSignInAgain()
        }
    }
    signedIn.signInAgain?.let {
        SignInAgainSheet(it, state.account?.person?.email.orEmpty(), session.newPassword, session::closeSignInAgain, session::signInAgain)
    }
}

/** A mailbox: its name, the Inbox's tabs, and its conversations, those of a day in one group. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun MailListContent(state: MailListUiState, link: Link, unsent: List<Unsent> = emptyList(), onAction: (MailListAction) -> Unit) {
    val scroll = rememberLazyListState()
    val isComposeWide by remember { derivedStateOf { scroll.lastScrolledBackward || !scroll.canScrollBackward } }
    var choosesMailbox by rememberSaveable { mutableStateOf(false) }
    Scaffold(
        topBar = { MailListTopBar(state.account) { onAction(MailListAction.Search) } },
        floatingActionButton = {
            ExtendedFloatingActionButton(
                text = { Text(stringResource(R.string.compose)) },
                icon = { Icon(painterResource(R.drawable.ic_square_pen), stringResource(R.string.compose), Modifier.size(24.dp)) },
                onClick = { onAction(MailListAction.Compose) },
                expanded = isComposeWide,
                containerColor = MaterialTheme.colorScheme.primary,
            )
        },
        containerColor = MaterialTheme.colorScheme.surfaceContainer,
    ) { bars ->
        val direction = LocalLayoutDirection.current
        PullToRefreshBox(state.isChecking, { onAction(MailListAction.CheckNow) }, Modifier.fillMaxSize().padding(top = bars.calculateTopPadding())) {
            LazyColumn(
                Modifier.fillMaxSize(),
                scroll,
                PaddingValues(bars.calculateStartPadding(direction), 0.dp, bars.calculateEndPadding(direction), bars.calculateBottomPadding() + 96.dp),
            ) {
                // Nothing before the heading is there: the list would start below it.
                val folder = state.folder
                if (folder == null) {
                    // Before the first sync there are no mailboxes, and why it can't run is all there is to say.
                    if (link.trouble != null) item("no mailboxes") { SyncNotice(link) { onAction(MailListAction.SignInAgain) } }
                    return@LazyColumn
                }
                item("heading") { MailboxHeading(state.title, state.status, link) { choosesMailbox = true } }
                item("sync") { SyncNotice(link) { onAction(MailListAction.SignInAgain) } }
                items(unsent, { "unsent ${it.draft}" }) {
                    StandingNotice(stringResource(R.string.not_sent, it.reason), stringResource(R.string.open_unsent)) { onAction(MailListAction.OpenDraft(it.draft)) }
                }
                if (state.isScheduledOpen) {
                    if (state.isRead && state.scheduled.isEmpty()) item("empty") { EmptyScheduled() }
                    scheduledLines(state.scheduled, link, onAction)
                    return@LazyColumn
                }
                if (folder.role == FolderRole.INBOX && state.tabs.size > 1) {
                    stickyHeader("tabs") {
                        Choices(state.tabs, state.tab, { it.name }) {
                            scroll.requestScrollToItem(0)
                            onAction(MailListAction.ChooseTab(it))
                        }
                    }
                }
                // Until the first sync has been through, nobody knows whether a mailbox is empty.
                if (state.isRead && state.lines.isEmpty() && state.draftsHere.isEmpty() && (link == Link.InStep || folder.updated != null)) {
                    item("empty") { EmptyMailbox(folder, state.folders.any { it.role == FolderRole.ARCHIVE }) }
                }
                if (state.draftsHere.isNotEmpty()) {
                    item("drafts here") { DayHeading(stringResource(R.string.only_on_this_phone)) }
                    itemsIndexed(state.draftsHere, { _, draft -> "draft ${draft.id}" }) { position, draft ->
                        Box(Modifier.animateItem().padding(horizontal = 8.dp).padding(bottom = ListItemDefaults.SegmentedGap)) {
                            ThreadRow(draft, ListItemDefaults.segmentedShapes(position, state.draftsHere.size), null) { onAction(MailListAction.OpenDraft(draft.id)) }
                        }
                    }
                }
                // The rows hold on to these rather than to the folder, which every refresh reads anew.
                val (id, canArchive) = folder.id to folder.canArchive
                items(state.lines.size, key = { state.lines[it].key }, contentType = { state.lines[it] is Line.Day }) { position ->
                    when (val line = state.lines[position]) {
                        is Line.Day -> DayHeading(dayHeading(line.date))
                        is Line.Thread -> {
                            val row = state.rows[line.id]
                            // Mail that comes in moves the line to another page, whose rows are then asked for.
                            LaunchedEffect(row == null, position) { if (row == null) onAction(MailListAction.Show(position)) }
                            val archive = { onAction(MailListAction.Archive(line.id, id)) }
                            val place = Modifier.animateItem().padding(horizontal = 8.dp).padding(bottom = ListItemDefaults.SegmentedGap)
                            SwipeToArchive(canArchive, archive, place) {
                                ThreadRow(row, state.shapesAt(position), archive.takeIf { canArchive }) { onAction(MailListAction.Open(line.id, id)) }
                            }
                        }
                    }
                }
            }
        }
    }
    if (choosesMailbox) {
        MailboxesSheet(state, { choosesMailbox = false }) {
            scroll.requestScrollToItem(0)
            onAction(it)
        }
    }
}

private val Line.key: Any
    get() = when (this) {
        is Line.Day -> date.toString()
        is Line.Thread -> id.toLong()
    }

private val MailListUiState.title: String
    @Composable get() = if (isScheduledOpen) stringResource(R.string.scheduled) else folder?.title.orEmpty()

/** How full the mailbox shown is, and how fresh. */
private val MailListUiState.status: String
    @Composable get() = when {
        !isScheduledOpen -> folder?.status.orEmpty()
        scheduled.isEmpty() -> ""
        else -> stringResource(R.string.waiting_count, scheduledCount.toString())
    }

/** The corners of the row at [position]: round at the ends of its day. */
@Composable
private fun MailListUiState.shapesAt(position: Int) = when {
    lines.getOrNull(position - 1) !is Line.Thread -> ListItemDefaults.segmentedShapes(0, if (lines.getOrNull(position + 1) is Line.Thread) 2 else 1)
    lines.getOrNull(position + 1) !is Line.Thread -> ListItemDefaults.segmentedShapes(1, 2)
    else -> ListItemDefaults.segmentedShapes(1, 3)
}
