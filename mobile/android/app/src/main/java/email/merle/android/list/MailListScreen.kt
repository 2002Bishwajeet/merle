package email.merle.android.list

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.calculateEndPadding
import androidx.compose.foundation.layout.calculateStartPadding
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.material3.ExtendedFloatingActionButton
import androidx.compose.material3.Icon
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import email.merle.android.R
import email.merle.core.FolderRole

@Composable
fun MailListScreen(viewModel: MailListViewModel, open: (ULong) -> Unit) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    MailListContent(state) { action ->
        when (action) {
            is MailListAction.ChooseFolder -> viewModel.choose(action.folder)
            is MailListAction.ChooseTab -> viewModel.choose(action.tab)
            is MailListAction.Show -> viewModel.show(action.position)
            is MailListAction.Open -> open(action.thread)
            is MailListAction.Archive -> viewModel.archive(action.thread)
            is MailListAction.NotBuilt -> viewModel.sayNotBuilt(action.feature)
        }
    }
}

/** A mailbox: its name, the Inbox's tabs, and its conversations, those of a day in one group. */
@Composable
fun MailListContent(state: MailListUiState, onAction: (MailListAction) -> Unit) {
    val scroll = rememberLazyListState()
    val isComposeWide by remember { derivedStateOf { scroll.lastScrolledBackward || !scroll.canScrollBackward } }
    var choosesMailbox by rememberSaveable { mutableStateOf(false) }
    val folder = state.folder
    Scaffold(
        topBar = { if (!state.isOpening && state.failure == null) MailListTopBar(state.account) { onAction(MailListAction.NotBuilt(R.string.search)) } },
        floatingActionButton = {
            if (folder != null && !state.isOpening) {
                ExtendedFloatingActionButton(
                    text = { Text(stringResource(R.string.compose)) },
                    icon = { Icon(painterResource(R.drawable.ic_square_pen), stringResource(R.string.compose), Modifier.size(24.dp)) },
                    onClick = { onAction(MailListAction.NotBuilt(R.string.compose)) },
                    expanded = isComposeWide,
                    containerColor = MaterialTheme.colorScheme.primary,
                )
            }
        },
        containerColor = MaterialTheme.colorScheme.surfaceContainer,
    ) { bars ->
        when {
            state.isOpening -> Unit
            folder == null || state.failure != null -> CannotOpen(state.failure.orEmpty(), Modifier.padding(bars))
            else -> {
                val direction = LocalLayoutDirection.current
                LazyColumn(
                    Modifier.fillMaxSize().padding(top = bars.calculateTopPadding()),
                    scroll,
                    PaddingValues(bars.calculateStartPadding(direction), 0.dp, bars.calculateEndPadding(direction), bars.calculateBottomPadding() + 96.dp),
                ) {
                    item("heading") { MailboxHeading(folder) { choosesMailbox = true } }
                    if (folder.role == FolderRole.INBOX && state.tabs.size > 1) {
                        stickyHeader("tabs") {
                            InboxTabs(state.tabs, state.tab) {
                                scroll.requestScrollToItem(0)
                                onAction(MailListAction.ChooseTab(it))
                            }
                        }
                    }
                    if (state.lines.isEmpty()) item("empty") { EmptyMailbox(folder, state.folders.any { it.role == FolderRole.ARCHIVE }) }
                    items(state.lines.size, key = { state.lines[it].key }, contentType = { state.lines[it] is Line.Day }) { position ->
                        when (val line = state.lines[position]) {
                            is Line.Day -> DayHeading(line.date)
                            is Line.Thread -> {
                                val row = state.rows[line.id]
                                LaunchedEffect(row == null) { onAction(MailListAction.Show(position)) }
                                val archive = { onAction(MailListAction.Archive(line.id)) }
                                val place = Modifier.animateItem().padding(horizontal = 8.dp).padding(bottom = ListItemDefaults.SegmentedGap)
                                SwipeToArchive(folder.canArchive, archive, place) {
                                    ThreadRow(row, state.shapesAt(position), archive.takeIf { folder.canArchive }) { onAction(MailListAction.Open(line.id)) }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    if (choosesMailbox) {
        MailboxesSheet(state.folders, folder, { choosesMailbox = false }) {
            scroll.requestScrollToItem(0)
            onAction(MailListAction.ChooseFolder(it))
        }
    }
}

private val Line.key: Any
    get() = when (this) {
        is Line.Day -> date.toString()
        is Line.Thread -> id.toLong()
    }

/** The corners of the row at [position]: round at the ends of its day. */
@Composable
private fun MailListUiState.shapesAt(position: Int) = when {
    lines.getOrNull(position - 1) !is Line.Thread -> ListItemDefaults.segmentedShapes(0, if (lines.getOrNull(position + 1) is Line.Thread) 2 else 1)
    lines.getOrNull(position + 1) !is Line.Thread -> ListItemDefaults.segmentedShapes(1, 2)
    else -> ListItemDefaults.segmentedShapes(1, 3)
}

@Composable
private fun CannotOpen(reason: String, modifier: Modifier) = Column(modifier.padding(24.dp), Arrangement.spacedBy(8.dp)) {
    Text(stringResource(R.string.cannot_open), style = MaterialTheme.typography.titleLarge)
    Text(reason, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
}
