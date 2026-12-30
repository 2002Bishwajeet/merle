package email.merle.android.list

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.android.data.shown
import email.merle.android.design.Mark
import email.merle.android.session.Link
import email.merle.android.session.trouble

/** Why no new mail comes in, above the list; nothing while it does. */
@Composable
fun SyncNotice(link: Link, signInAgain: () -> Unit) {
    val reason = link.trouble ?: return
    Row(Modifier.fillMaxWidth().padding(horizontal = 24.dp, vertical = 8.dp), Arrangement.spacedBy(12.dp)) {
        Mark(R.drawable.ic_triangle_alert, MaterialTheme.colorScheme.onSurfaceVariant, size = 18.dp)
        Column {
            Text(
                reason.shown,
                Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            // The button's text lines up with the reason above it.
            if (link is Link.Refused) TextButton(signInAgain, ButtonDefaults.shapes(), Modifier.offset(x = (-16).dp)) { Text(stringResource(R.string.sign_in_again)) }
        }
    }
}
