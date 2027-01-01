package email.merle.android.compose

import androidx.activity.compose.BackHandler
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.ui.res.stringResource
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import email.merle.android.R

/** Writing a message, until it [ended] one way or another. It is put away once something else [isWanted]. */
@Composable
fun ComposeScreen(viewModel: ComposeViewModel, isWanted: Boolean = false, ended: (ComposeUiState.Ending) -> Unit) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    LaunchedEffect(isWanted) { if (isWanted) viewModel.on(ComposeAction.Close) }
    LaunchedEffect(state.ending) { state.ending?.let(ended) }
    LifecycleEventEffect(Lifecycle.Event.ON_STOP) { viewModel.keepNow() }
    BackHandler { viewModel.on(ComposeAction.Close) }
    ComposeContent(state, viewModel.typed, viewModel.subject, viewModel.letter, viewModel::on)
    state.question?.let { question ->
        AlertDialog(
            onDismissRequest = { viewModel.on(ComposeAction.DontSend) },
            title = { Text(stringResource(R.string.send_anyway_title)) },
            text = { Text(question) },
            confirmButton = { TextButton({ viewModel.on(ComposeAction.SendAnyway) }) { Text(stringResource(R.string.send_anyway)) } },
            dismissButton = { TextButton({ viewModel.on(ComposeAction.DontSend) }) { Text(stringResource(R.string.cancel)) } },
        )
    }
}
