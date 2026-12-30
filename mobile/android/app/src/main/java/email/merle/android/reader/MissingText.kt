package email.merle.android.reader

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.size
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import email.merle.android.R
import email.merle.android.design.color
import email.merle.android.design.reading

/** In the place of a text that isn't on this phone: that it is coming, or how to get it. */
@Composable
fun MissingText(isFetching: Boolean, get: () -> Unit) {
    val quiet = MaterialTheme.colorScheme.onSurfaceVariant
    if (isFetching) {
        Row(horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically) {
            CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp)
            Text(stringResource(R.string.getting_email), style = reading, color = quiet)
        }
    } else {
        Column {
            Text(stringResource(R.string.not_downloaded), style = reading, color = quiet)
            TextButton(get, ButtonDefaults.shapes(), Modifier.offset(x = (-16).dp)) { Text(stringResource(R.string.get_it_now)) }
        }
    }
}
