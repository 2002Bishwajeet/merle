package email.merle.android.compose

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.wrapContentHeight
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.unit.dp
import email.merle.android.design.isLargeText

/** A [field] beside its [name], or below it where the text is large. TalkBack hears the name from the field. */
@Composable
fun Named(name: String, field: @Composable () -> Unit) {
    val color = MaterialTheme.colorScheme.onSurfaceVariant
    if (isLargeText) {
        Column(Modifier.padding(top = 8.dp)) {
            Text(name, Modifier.clearAndSetSemantics {}, color)
            field()
        }
    } else {
        Row(Modifier.heightIn(min = 52.dp).padding(vertical = 2.dp), Arrangement.spacedBy(12.dp)) {
            // Beside the first line, however many there are.
            Text(name, Modifier.clearAndSetSemantics {}.heightIn(min = 48.dp).wrapContentHeight(), color)
            field()
        }
    }
}
