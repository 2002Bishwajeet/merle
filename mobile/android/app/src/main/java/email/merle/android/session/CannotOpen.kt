package email.merle.android.session

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.android.data.Words
import email.merle.android.data.shown

@Composable
fun CannotOpen(reason: Words) = Column(Modifier.safeDrawingPadding().padding(24.dp), Arrangement.spacedBy(8.dp)) {
    Text(stringResource(R.string.cannot_open), Modifier.semantics { heading() }, style = MaterialTheme.typography.titleLarge)
    Text(reason.shown, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
}
