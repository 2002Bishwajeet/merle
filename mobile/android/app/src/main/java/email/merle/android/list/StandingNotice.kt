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
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.android.design.Mark

/** Something above the list that stays until it is put right, and how. */
@Composable
fun StandingNotice(words: String, action: String?, act: () -> Unit) = Row(
    Modifier.fillMaxWidth().padding(horizontal = 24.dp, vertical = 8.dp),
    Arrangement.spacedBy(12.dp),
) {
    Mark(R.drawable.ic_triangle_alert, MaterialTheme.colorScheme.onSurfaceVariant, size = 18.dp)
    Column {
        Text(
            words,
            Modifier.semantics { liveRegion = LiveRegionMode.Polite },
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        // The button's text lines up with the words above it.
        if (action != null) TextButton(act, ButtonDefaults.shapes(), Modifier.offset(x = (-16).dp)) { Text(action) }
    }
}
