package email.merle.android.navigation

import androidx.compose.material3.AlertDialog
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Snackbar
import androidx.compose.material3.SnackbarDuration
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.SnackbarResult
import androidx.compose.material3.SnackbarVisuals
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import email.merle.android.R
import email.merle.android.data.Notice
import email.merle.android.data.shown
import email.merle.android.list.MailListViewModel
import java.time.Duration
import java.time.Instant
import kotlinx.coroutines.withTimeoutOrNull

/** How long a notice stays once its message left. */
private const val AFTER_LEAVING = 6_000L

/** What was just done, with a way back where there is one. What interrupts a message being written has to be answered. */
@Composable
fun Notices(list: MailListViewModel, isWriting: Boolean, undo: (Notice) -> Unit, modifier: Modifier) {
    val state by list.uiState.collectAsStateWithLifecycle()
    val notice = state.notice
    if (notice?.interrupts == true && isWriting) {
        AlertDialog(
            onDismissRequest = { list.heard(notice) },
            text = { Text(notice.words.shown) },
            confirmButton = { TextButton({ list.heard(notice) }) { Text(stringResource(R.string.ok)) } },
        )
        return
    }
    val snackbars = remember { SnackbarHostState() }
    val action = stringResource(R.string.undo)
    val context = LocalContext.current
    LaunchedEffect(notice) {
        if (notice == null) return@LaunchedEffect
        val visuals = NoticeVisuals(notice, notice.words.text(context), action.takeIf { notice.canUndo(Instant.now()) })
        val leaves = notice.leaves
        val result = if (leaves == null) snackbars.showSnackbar(visuals) else {
            withTimeoutOrNull(Duration.between(Instant.now(), leaves).toMillis().coerceAtLeast(0) + AFTER_LEAVING) { snackbars.showSnackbar(visuals) }
        }
        list.heard(notice)
        if (result == SnackbarResult.ActionPerformed) undo(notice)
    }
    SnackbarHost(snackbars, modifier) { data ->
        val shown = (data.visuals as? NoticeVisuals)?.notice
        if (shown?.leaves == null) Snackbar(data, shape = MaterialTheme.shapes.medium) else Countdown(shown, shown.leaves, data::performAction)
    }
}

private class NoticeVisuals(val notice: Notice, override val message: String, override val actionLabel: String?) : SnackbarVisuals {
    override val withDismissAction = false
    override val duration = when {
        notice.leaves != null || notice.isWorking -> SnackbarDuration.Indefinite
        actionLabel != null -> SnackbarDuration.Long
        else -> SnackbarDuration.Short
    }
}
