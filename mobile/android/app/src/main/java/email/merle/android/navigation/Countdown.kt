package email.merle.android.navigation

import androidx.compose.foundation.layout.padding
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Snackbar
import androidx.compose.material3.SnackbarDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.produceState
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.android.data.Notice
import email.merle.android.data.shown
import java.time.Duration
import java.time.Instant
import kotlinx.coroutines.delay

/** "Sending in 9 s", a second less just after each full one before the message [leaves]. */
@Composable
fun Countdown(notice: Notice, leaves: Instant, undo: () -> Unit) {
    val now by produceState(Instant.now(), leaves) {
        while (value < leaves) {
            delay(Duration.between(value, leaves).toMillis() % 1000 + 10)
            value = Instant.now()
        }
    }
    val spoken = notice.words.shown
    Snackbar(
        Modifier.padding(12.dp),
        action = if (notice.canUndo(now)) ({
            TextButton(undo, colors = ButtonDefaults.textButtonColors(contentColor = SnackbarDefaults.actionColor)) { Text(stringResource(R.string.undo)) }
        }) else null,
        shape = MaterialTheme.shapes.medium,
    ) {
        // TalkBack isn't told every second.
        Text(notice.wordsAt(now).shown, Modifier.clearAndSetSemantics { contentDescription = spoken }, style = TextStyle(fontFeatureSettings = "tnum"))
    }
}
