package email.merle.android.reader

import androidx.annotation.StringRes
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.android.design.color
import email.merle.core.RemoteImages

/** Why an email's images aren't shown, and how to show them where that is allowed. */
@Composable
fun ImagesNotice(images: RemoteImages, load: () -> Unit, always: () -> Unit) {
    val note = when (images) {
        RemoteImages.NONE, RemoteImages.LOADED -> return
        RemoteImages.NEVER_IN_ENCRYPTED -> R.string.images_encrypted
        RemoteImages.NEVER_IN_JUNK -> R.string.images_junk
        RemoteImages.BLOCKED -> R.string.images_blocked
    }
    FlowRow(Modifier.padding(top = 8.dp).fillMaxWidth(), Arrangement.SpaceBetween, itemVerticalAlignment = Alignment.CenterVertically) {
        Text(stringResource(note), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
        if (images == RemoteImages.BLOCKED) {
            FlowRow {
                SpokenButton(R.string.load, R.string.load_images, load)
                SpokenButton(R.string.always_for_sender, R.string.always_load_images, always)
            }
        }
    }
}

/** A button that says more to TalkBack than it has room to show. */
@Composable
private fun SpokenButton(@StringRes word: Int, @StringRes spoken: Int, onClick: () -> Unit) {
    val label = stringResource(spoken)
    TextButton(onClick, ButtonDefaults.shapes(), Modifier.semantics { contentDescription = label }) {
        Text(stringResource(word), Modifier.clearAndSetSemantics {})
    }
}
