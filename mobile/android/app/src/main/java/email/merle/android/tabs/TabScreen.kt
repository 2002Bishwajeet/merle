package email.merle.android.tabs

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.IconButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import email.merle.android.R
import email.merle.android.design.Mark
import email.merle.android.design.PageBar
import email.merle.android.list.MailListViewModel
import email.merle.core.TabSettings

/** One tab of the Inbox. [list] takes back that it was deleted, which outlives this screen. */
@Composable
fun TabScreen(viewModel: TabViewModel, list: MailListViewModel, isLeft: Boolean, showMail: () -> Unit, close: () -> Unit) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    var isRenaming by rememberSaveable { mutableStateOf(false) }
    LaunchedEffect(isLeft) { if (isLeft) viewModel.leave() }
    TabContent(state, viewModel.typed) { action ->
        when (action) {
            TabAction.Back -> close()
            TabAction.Rename -> isRenaming = true
            is TabAction.Add -> viewModel.add(action.kind)
            is TabAction.Remove -> viewModel.remove(action.rule)
            is TabAction.Learn -> viewModel.learn(action.learns)
            TabAction.ShowMail -> showMail()
            TabAction.Delete -> {
                viewModel.giveUp()
                close()
                list.deleteTab(viewModel.tab, state.settings?.name.orEmpty())
            }
        }
    }
    if (isRenaming) {
        NameSheet(stringResource(R.string.rename_tab), stringResource(R.string.rename), state.settings?.name.orEmpty(), { isRenaming = false }) { viewModel.rename(it) }
    }
}

@Composable
fun TabContent(state: TabUiState, typed: Map<RuleKind, TextFieldState>, onAction: (TabAction) -> Unit) = Scaffold(
    topBar = { PageBar(stringResource(R.string.back_to, stringResource(R.string.inbox_tabs))) { onAction(TabAction.Back) } },
    containerColor = MaterialTheme.colorScheme.surfaceContainer,
) { bars ->
    val tab = state.settings ?: return@Scaffold
    Column(Modifier.padding(bars).imePadding().verticalScroll(rememberScrollState()).padding(horizontal = 8.dp).padding(bottom = 16.dp)) {
        Surface(Modifier.fillMaxWidth(), MaterialTheme.shapes.extraLarge) {
            Column(Modifier.padding(start = 16.dp, top = 8.dp, end = 16.dp, bottom = 8.dp), Arrangement.spacedBy(16.dp)) {
                Heading(tab) { onAction(TabAction.Rename) }
                if (tab.own) {
                    for ((kind, title) in listOf(RuleKind.FROM to R.string.from, RuleKind.SUBJECT to R.string.subject_has, RuleKind.LIST to R.string.mailing_list)) {
                        RuleField(stringResource(title), kind, state, typed.getValue(kind), { onAction(TabAction.Add(kind)) }) { onAction(TabAction.Remove(it)) }
                    }
                }
                if (!tab.isPrimary) Learning(tab.learns) { onAction(TabAction.Learn(it)) }
                HorizontalDivider()
                Belonging(tab, if (tab.own) state.belonging else tab.conversations) { onAction(TabAction.ShowMail) }
                if (tab.own) {
                    HorizontalDivider()
                    Deletion(tab.name) { onAction(TabAction.Delete) }
                }
            }
        }
    }
}

@Composable
private fun Heading(tab: TabSettings, rename: () -> Unit) = Column {
    Row(verticalAlignment = Alignment.CenterVertically) {
        Text(tab.name, Modifier.weight(1f).semantics { heading() }, style = MaterialTheme.typography.headlineSmall)
        IconButton(rename, IconButtonDefaults.shapes()) { Icon(painterResource(R.drawable.ic_square_pen), stringResource(R.string.rename_name, tab.name)) }
    }
    Text(if (tab.own) stringResource(R.string.tab_rules) else tab.takes, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
}

@Composable
private fun Learning(learns: Boolean, learn: (Boolean) -> Unit) =
    Row(Modifier.fillMaxWidth().toggleable(learns, role = Role.Switch, onValueChange = learn), Arrangement.spacedBy(16.dp), Alignment.CenterVertically) {
        Column(Modifier.weight(1f)) {
            Text(stringResource(R.string.learn), style = MaterialTheme.typography.bodyLarge)
            Text(stringResource(R.string.learn_line), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        Switch(learns, null)
    }

/** How much belongs here, and the way to it. */
@Composable
private fun Belonging(tab: TabSettings, count: ULong?, show: () -> Unit) = Row(
    Modifier.fillMaxWidth().clickable(!tab.hidden, stringResource(R.string.show_tab), Role.Button, onClick = show).semantics { liveRegion = LiveRegionMode.Polite }.heightIn(min = 48.dp),
    Arrangement.spacedBy(12.dp),
    Alignment.CenterVertically,
) {
    Text(count?.let { belonging(it) }.orEmpty(), Modifier.weight(1f), style = MaterialTheme.typography.bodyLarge)
    if (!tab.hidden) Mark(R.drawable.ic_chevron_right, MaterialTheme.colorScheme.onSurfaceVariant, size = 18.dp)
}

@Composable
private fun Deletion(name: String, delete: () -> Unit) {
    var isAsked by rememberSaveable { mutableStateOf(false) }
    val red = ButtonDefaults.textButtonColors(contentColor = MaterialTheme.colorScheme.error)
    // The button's text lines up with what is above it.
    TextButton({ isAsked = true }, ButtonDefaults.shapes(), Modifier.offset(x = (-16).dp), colors = red) { Text(stringResource(R.string.delete_tab_more)) }
    if (isAsked) {
        AlertDialog(
            onDismissRequest = { isAsked = false },
            title = { Text(stringResource(R.string.delete_tab_title, name)) },
            text = { Text(stringResource(R.string.delete_tab_line)) },
            confirmButton = {
                TextButton({
                    isAsked = false
                    delete()
                }, colors = red) { Text(stringResource(R.string.delete_tab)) }
            },
            dismissButton = { TextButton({ isAsked = false }) { Text(stringResource(R.string.cancel)) } },
        )
    }
}
