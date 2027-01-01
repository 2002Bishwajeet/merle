package email.merle.android.list

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.calculateEndPadding
import androidx.compose.foundation.layout.calculateStartPadding
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.material3.DrawerValue
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ExtendedFloatingActionButton
import androidx.compose.material3.Icon
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalNavigationDrawer
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.material3.rememberDrawerState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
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
import email.merle.android.design.TimeSheet
import email.merle.android.design.dayHeading
import email.merle.android.design.momentOf
import email.merle.android.session.Link
import email.merle.android.session.SessionUiState
import email.merle.android.session.SessionViewModel
import email.merle.android.signin.SignInAgainSheet
import email.merle.core.Chosen
import email.merle.core.FolderRole
import email.merle.core.ListAction
import kotlinx.coroutines.launch

@Composable
fun MailListScreen(viewModel: MailListViewModel, session: SessionViewModel, go: (MailListAction.Go) -> Unit) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    val signedIn by session.uiState.collectAsStateWithLifecycle()
    val unsent by viewModel.unsent.collectAsStateWithLifecycle()
    val context = LocalContext.current
    MailListContent(state, signedIn, unsent) { action ->
        when (action) {
            is MailListAction.ChooseAccount -> viewModel.openInbox(action.account)
            is MailListAction.ChooseFolder -> viewModel.choose(action.folder)
            is MailListAction.ChooseTab -> viewModel.choose(action.tab)
            is MailListAction.OpenPlace -> viewModel.open(action.place)
            is MailListAction.Show -> viewModel.show(action.position)
            is MailListAction.Go -> go(action)
            is MailListAction.Select -> viewModel.select(action.chosen)
            is MailListAction.Toggle -> viewModel.toggle(action.chosen)
            MailListAction.SelectAll -> viewModel.selectAll()
            MailListAction.StopSelecting -> viewModel.stopSelecting()
            is MailListAction.Perform -> viewModel.perform(action.action, action.chosen)
            is MailListAction.Act -> viewModel.act(action.action, action.chosen)
            is MailListAction.Answer -> viewModel.answer(action.action)
            is MailListAction.Unsnooze -> viewModel.unsnooze(action.chosen)
            is MailListAction.SendNow -> viewModel.sendNow(action.draft)
            is MailListAction.Reschedule -> viewModel.reschedule(action.draft, action.at, momentOf(context, action.at))
            is MailListAction.DeleteScheduled -> viewModel.deleteScheduled(action.draft)
            MailListAction.CheckNow -> {
                viewModel.showChecking()
                session.checkNow()
            }
            is MailListAction.SignInAgain -> session.askToSignInAgain(action.account)
        }
    }
    signedIn.signInAgain?.let { asked ->
        val email = signedIn.accounts.firstOrNull { it.id == asked.account }?.person?.email.orEmpty()
        SignInAgainSheet(asked, email, asked.account in signedIn.refusals, session.newPassword, session::closeSignInAgain, session::signInAgain)
    }
}

/** A mailbox with the others beside it. */
@Composable
fun MailListContent(state: MailListUiState, session: SessionUiState, unsent: List<Unsent> = emptyList(), onAction: (MailListAction) -> Unit) {
    val scroll = rememberLazyListState()
    val drawer = rememberDrawerState(DrawerValue.Closed)
    val scope = rememberCoroutineScope()
    val choose = { action: MailListAction ->
        scope.launch { drawer.close() }
        scroll.requestScrollToItem(0)
        onAction(action)
    }
    ModalNavigationDrawer({ MailboxesDrawer(drawer, state, choose) }, drawerState = drawer, gesturesEnabled = drawer.isOpen || state.hasMailboxes && !state.isSelecting) {
        MailboxPage(state, session, unsent, scroll, { scope.launch { drawer.open() } }, onAction)
    }
    state.asked?.let { asked ->
        val leave = { onAction(MailListAction.Answer(null)) }
        if (asked.action == RowAction.SNOOZE) {
            TimeSheet(stringResource(R.string.snooze_until), stringResource(R.string.snooze_now), R.drawable.ic_alarm_clock, leave) { onAction(MailListAction.Answer(ListAction.Snooze(it))) }
        } else {
            MoveSheet(destinations(state.foldersOf(asked.chosen), state.folders, state.tabs), state.tab?.id, leave) { onAction(MailListAction.Answer(it)) }
        }
    }
}

/** Its name, the Inbox's tabs, and its conversations, those of a day in one group. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun MailboxPage(state: MailListUiState, session: SessionUiState, unsent: List<Unsent>, scroll: LazyListState, openMailboxes: () -> Unit, onAction: (MailListAction) -> Unit) {
    val isComposeWide by remember { derivedStateOf { scroll.lastScrolledBackward || !scroll.canScrollBackward } }
    BackHandler(state.isSelecting) { onAction(MailListAction.StopSelecting) }
    Scaffold(
        topBar = {
            if (state.isSelecting) SelectingBar(state, onAction) else MailListTopBar(state, session.photos, openMailboxes) {
                if (it is MailListAction.ChooseAccount) scroll.requestScrollToItem(0)
                onAction(it)
            }
        },
        bottomBar = { if (state.isSelecting) SelectionBar(state, onAction) },
        floatingActionButton = {
            if (!state.isSelecting) {
                ExtendedFloatingActionButton(
                    text = { Text(stringResource(R.string.compose)) },
                    icon = { Icon(painterResource(R.drawable.ic_square_pen), stringResource(R.string.compose), Modifier.size(24.dp)) },
                    onClick = { onAction(MailListAction.Compose) },
                    expanded = isComposeWide,
                    containerColor = MaterialTheme.colorScheme.primary,
                )
            }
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
                // Nothing before the heading is there: the list would start below it. Before the first sync there are no
                // mailboxes, and why it can't run is all there is to say.
                if (state.hasMailboxes) item("heading") { MailboxHeading(state, session) }
                items(state.accounts.filter { it in state.shown || it.id in session.refusals }, { "sync ${it.id}" }) { account ->
                    SyncNotice(account, session) { onAction(MailListAction.SignInAgain(account.id)) }
                }
                if (!state.hasMailboxes) return@LazyColumn
                items(unsent, { "unsent ${it.draft}" }) {
                    StandingNotice(stringResource(R.string.not_sent, it.reason), stringResource(R.string.open_unsent)) { onAction(MailListAction.OpenDraft(it.draft)) }
                }
                when (state.place) {
                    Place.SNOOZED -> {
                        if (state.isRead && state.snoozed.isEmpty() && state.snoozedCount == 0uL) item("empty") { EmptySnoozed() }
                        snoozedLines(state, onAction)
                    }
                    Place.SCHEDULED -> {
                        if (state.isRead && state.scheduled.isEmpty()) item("empty") { EmptyScheduled() }
                        scheduledLines(state.scheduled, session.stopped, onAction)
                    }
                    Place.MAIL -> {
                        if (state.isInbox && state.tabs.size > 1) {
                            stickyHeader("tabs") {
                                Choices(state.tabs, state.tab, { it.name }) {
                                    scroll.requestScrollToItem(0)
                                    onAction(MailListAction.ChooseTab(it))
                                }
                            }
                        }
                        conversations(state, session, openMailboxes, onAction)
                    }
                }
            }
        }
    }
}

private fun LazyListScope.conversations(state: MailListUiState, session: SessionUiState, openMailboxes: () -> Unit, onAction: (MailListAction) -> Unit) {
    // Until the first sync has been through, nobody knows whether a mailbox is empty.
    if (state.isRead && state.lines.isEmpty() && state.draftsHere.isEmpty() && state.mailboxes.all { it.updated != null || session.link(it.account) == Link.InStep }) {
        item("empty") { EmptyMailbox(state.folder?.role ?: FolderRole.INBOX, state.folder?.name.orEmpty(), state.folders.any { it.role == FolderRole.ARCHIVE }) }
    }
    if (state.draftsHere.isNotEmpty()) {
        item("drafts here") { DayHeading(stringResource(R.string.only_on_this_phone)) }
        itemsIndexed(state.draftsHere, { _, draft -> "draft ${draft.id}" }) { position, draft ->
            Box(Modifier.animateItem().padding(horizontal = 8.dp).padding(bottom = ListItemDefaults.SegmentedGap)) {
                ThreadRow(draft, ListItemDefaults.segmentedShapes(position, state.draftsHere.size), isEnabled = !state.isSelecting) { onAction(MailListAction.OpenDraft(draft.id)) }
            }
        }
    }
    val offered = state.offered
    items(state.lines.size, key = { state.lines[it].key }, contentType = { state.lines[it] is Line.Day }) { position ->
        when (val line = state.lines[position]) {
            is Line.Day -> DayHeading(dayHeading(line.date))
            is Line.Thread -> {
                // Mail that comes in moves the line to another page, whose rows are then asked for.
                val isMissing = line.chosen !in state.rows
                LaunchedEffect(isMissing, position) { if (isMissing) onAction(MailListAction.Show(position)) }
                val place = Modifier.animateItem().padding(horizontal = 8.dp).padding(bottom = ListItemDefaults.SegmentedGap)
                ConversationRow(
                    line.chosen,
                    state.rows[line.chosen],
                    offered[line.chosen.folder] ?: Offered(),
                    isSelected = if (state.isSelecting) line.chosen in state.selected else null,
                    isEnabled = !(state.isSelecting && state.isActing),
                    state.shapesAt(position),
                    place,
                    openMailboxes,
                    onAction,
                )
            }
        }
    }
}

val Chosen.key: Any get() = "$folder $thread"

private val Line.key: Any
    get() = when (this) {
        is Line.Day -> date.toString()
        is Line.Thread -> chosen.key
    }

/** The corners of the row at [position]: round at the ends of its day. */
@Composable
private fun MailListUiState.shapesAt(position: Int) = when {
    lines.getOrNull(position - 1) !is Line.Thread -> ListItemDefaults.segmentedShapes(0, if (lines.getOrNull(position + 1) is Line.Thread) 2 else 1)
    lines.getOrNull(position + 1) !is Line.Thread -> ListItemDefaults.segmentedShapes(1, 2)
    else -> ListItemDefaults.segmentedShapes(1, 3)
}
