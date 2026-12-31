package email.merle.android.list

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.android.design.Mark
import email.merle.android.design.QuietButton

/** The server refused the password, and the way to give it another. */
@Composable
fun RefusedNotice(words: String, update: () -> Unit) = Surface(
    Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 8.dp),
    MaterialTheme.shapes.large,
    MaterialTheme.colorScheme.surfaceContainerHigh,
) {
    Row(Modifier.padding(16.dp), Arrangement.spacedBy(12.dp)) {
        Mark(R.drawable.ic_key_round, MaterialTheme.colorScheme.error, size = 18.dp)
        Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
            Text(words, style = MaterialTheme.typography.bodyMedium)
            QuietButton(stringResource(R.string.update_password), onClick = update)
        }
    }
}
