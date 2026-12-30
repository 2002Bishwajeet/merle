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
import email.merle.core.SendQuestion

/** Writing a message, until it [ended] one way or another. */
@Composable
fun ComposeScreen(viewModel: ComposeViewModel, ended: (ComposeUiState.Ending) -> Unit) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    LaunchedEffect(state.ending) { state.ending?.let(ended) }
    LifecycleEventEffect(Lifecycle.Event.ON_STOP) { viewModel.keepNow() }
    BackHandler { viewModel.on(ComposeAction.Close) }
    ComposeContent(state, viewModel.typed, viewModel.subject, viewModel.letter, viewModel::on)
    if (state.asks) {
        AlertDialog(
            onDismissRequest = { viewModel.on(ComposeAction.DontSend) },
            title = { Text(stringResource(R.string.send_anyway_title)) },
            text = { Text(state.state?.questions.orEmpty().map { it.words }.joinToString(" ")) },
            confirmButton = { TextButton({ viewModel.on(ComposeAction.Send(asItIs = true)) }) { Text(stringResource(R.string.send_anyway)) } },
            dismissButton = { TextButton({ viewModel.on(ComposeAction.DontSend) }) { Text(stringResource(R.string.cancel)) } },
        )
    }
}

private val SendQuestion.words: String
    @Composable get() = stringResource(
        when (this) {
            SendQuestion.NO_SUBJECT -> R.string.has_no_subject
            SendQuestion.FORGOTTEN_ATTACHMENT -> R.string.forgot_attachment
        },
    )
