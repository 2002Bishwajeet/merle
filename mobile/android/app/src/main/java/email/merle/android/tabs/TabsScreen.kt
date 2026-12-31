package email.merle.android.tabs

import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.calculateEndPadding
import androidx.compose.foundation.layout.calculateStartPadding
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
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
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.compose.ui.zIndex
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import email.merle.android.R
import email.merle.android.design.PageBar
import email.merle.android.design.SheetItem
import email.merle.android.design.SheetItems
import email.merle.android.design.announce
import email.merle.core.TabSettings

/** The Inbox's tabs from top to bottom, to be moved, hidden, added and opened. */
@Composable
fun TabsScreen(viewModel: TabsViewModel, open: (String) -> Unit, close: () -> Unit) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    var isAdding by rememberSaveable { mutableStateOf(false) }
    val view = LocalView.current
    val context = LocalContext.current
    LaunchedEffect(viewModel) { viewModel.moved.collect { view.announce(it.text(context)) } }
    TabsContent(state, viewModel::move, viewModel::hide, { isAdding = true }, open, close)
    if (isAdding) {
        NameSheet(stringResource(R.string.add_a_tab), stringResource(R.string.add), "", { isAdding = false }) { open(viewModel.add(it)) }
    }
}

@Composable
fun TabsContent(state: TabsUiState, move: (String, Int) -> Unit, hide: (TabSettings, Boolean) -> Unit, add: () -> Unit, open: (String) -> Unit, close: () -> Unit) = Scaffold(
    topBar = { PageBar(stringResource(R.string.back_to, stringResource(R.string.inbox)), close) },
    containerColor = MaterialTheme.colorScheme.surfaceContainer,
) { bars ->
    val scroll = rememberLazyListState()
    var dragged by remember { mutableStateOf<Dragged?>(null) }
    // With the one that is dragged where it would go: only where it is let go of is kept.
    val shown by remember(state) { derivedStateOf { dragged?.let { state.moved(it.tab, state.placeOf(it.over.tab)) } ?: state } }
    val drag = { tab: String, by: Float ->
        val before = dragged ?: Dragged(tab, scroll.layoutInfo.visibleItemsInfo.map { Slot("${it.key}", it.offset, it.size) }.filter { state.placeOf(it.tab) > 0 })
        dragged = before.copy(far = before.far + by)
    }
    val letGo = { tab: String ->
        val place = shown.placeOf(tab)
        dragged = null
        move(tab, place)
    }
    val direction = LocalLayoutDirection.current
    LazyColumn(
        Modifier.fillMaxSize().padding(top = bars.calculateTopPadding()),
        scroll,
        PaddingValues(bars.calculateStartPadding(direction) + 8.dp, 0.dp, bars.calculateEndPadding(direction) + 8.dp, bars.calculateBottomPadding() + 16.dp),
    ) {
        item {
            Column(Modifier.fillMaxWidth().padding(start = 16.dp, end = 16.dp, bottom = 16.dp)) {
                Text(stringResource(R.string.inbox_tabs), Modifier.semantics { heading() }, style = MaterialTheme.typography.headlineLarge)
                Text(stringResource(R.string.inbox_tabs_line), Modifier.padding(top = 8.dp), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        }
        itemsIndexed(shown.tabs, { _, tab -> tab.id }) { place, tab ->
            val drawn = dragged?.takeIf { it.tab == tab.id }
            val row = if (drawn != null) Modifier.zIndex(1f).graphicsLayer { translationY = drawn.offset } else Modifier.animateItem()
            val moves = listOf(R.string.move_up to -1, R.string.move_down to 1).filter { shown.canMove(tab.id, it.second) }
                .map { (label, steps) -> CustomAccessibilityAction(stringResource(label)) { move(tab.id, place + steps); true } }
            TabRow(
                tab,
                ListItemDefaults.segmentedShapes(place, shown.tabs.size),
                moves,
                Dragging({ drag(tab.id, it) }, { letGo(tab.id) }),
                row.padding(bottom = ListItemDefaults.SegmentedGap),
                { hide(tab, !tab.hidden) },
            ) { open(tab.id) }
        }
        item { SheetItems(listOf(SheetItem(R.drawable.ic_plus, stringResource(R.string.add_a_tab), pick = add)), Modifier.padding(top = 16.dp)) }
    }
}

/** Where a row is in the list. */
private data class Slot(val tab: String, val offset: Int, val size: Int)

/** A [tab] being dragged, which went [far] since it was in its slot of [slots], those of the tabs that can be moved. */
private data class Dragged(val tab: String, val slots: List<Slot>, val far: Float = 0f) {
    private val its = slots.first { it.tab == tab }

    /** The slot it is over, or the first or last beyond them. */
    val over = (its.offset + its.size / 2 + far).let { center -> slots.lastOrNull { it.offset <= center } ?: slots.first() }

    /** How far from its new place it is drawn, to stay under the finger. */
    val offset: Float get() = far + its.offset - if (over.offset > its.offset) over.offset + over.size - its.size else over.offset
}
