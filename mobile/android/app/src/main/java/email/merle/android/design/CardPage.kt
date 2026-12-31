package email.merle.android.design

import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp

/** A page below another, on a card or, where [isPlain], on the frame. [header] comes above its [title], and [back] says where the arrow leads. */
@Composable
fun CardPage(
    title: String,
    back: String,
    close: () -> Unit,
    line: String? = null,
    isPlain: Boolean = false,
    header: (@Composable () -> Unit)? = null,
    content: @Composable ColumnScope.() -> Unit,
) = Scaffold(topBar = { PageBar(back, close) }, containerColor = MaterialTheme.colorScheme.surfaceContainer) { bars ->
    Column(Modifier.padding(bars).imePadding().verticalScroll(rememberScrollState()).padding(horizontal = if (isPlain) 0.dp else 8.dp).padding(bottom = 16.dp)) {
        Surface(Modifier.fillMaxWidth(), MaterialTheme.shapes.extraLarge, if (isPlain) MaterialTheme.colorScheme.surfaceContainer else MaterialTheme.colorScheme.surface) {
            Column {
                if (header == null) PageHeading(title, line) else header()
                Column(Modifier.padding(bottom = 16.dp), content = content)
            }
        }
    }
}

@Composable
fun PageHeading(title: String, line: String?) = Column(Modifier.padding(start = 24.dp, top = 20.dp, end = 24.dp, bottom = 8.dp)) {
    Text(title, Modifier.semantics { heading() }, style = MaterialTheme.typography.headlineSmall)
    if (line != null) Text(line, Modifier.padding(top = 4.dp), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
}

/** What the rows below it are about. */
@Composable
fun CardHeading(title: String) =
    Text(title, Modifier.padding(start = 24.dp, top = 24.dp, end = 24.dp, bottom = 4.dp).semantics { heading() }, style = MaterialTheme.typography.titleMedium)
