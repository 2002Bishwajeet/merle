package email.merle.android.reader

import android.text.util.Linkify
import android.util.Patterns
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLinkStyles
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.withLink
import androidx.compose.ui.unit.dp
import email.merle.android.design.color
import email.merle.android.design.reading
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

private val paragraph = Regex("\\r?\\n[ \\t]*\\r?\\n\\s*")

/** Text as it was written, a paragraph at a time, with its web addresses as links. */
@Composable
fun PlainText(text: String) = SelectionContainer {
    val link = TextLinkStyles(SpanStyle(MaterialTheme.colorScheme.primary, textDecoration = TextDecoration.Underline))
    val plain = remember(text) { text.trim().split(paragraph) }
    // Looking for addresses in a long email takes longer than a frame, so its text shows first.
    val paragraphs by produceState(plain.map(::AnnotatedString), plain, link) {
        value = withContext(Dispatchers.Default) { plain.map { linked(it, link) } }
    }
    Column(verticalArrangement = Arrangement.spacedBy(16.dp)) {
        for (part in paragraphs) Text(part, style = reading, color = MaterialTheme.colorScheme.onSurface)
    }
}

/** [text] with its web and mail addresses as links. */
fun linked(text: String, style: TextLinkStyles? = null): AnnotatedString = buildAnnotatedString {
    var end = 0
    for (found in Patterns.WEB_URL.toRegex().findAll(text).filter { Linkify.sUrlMatchFilter.acceptMatch(text, it.range.first, it.range.last + 1) }) {
        // An address without a scheme is most often a file's name or two sentences with no space between.
        if (!found.value.startsWith("http://", true) && !found.value.startsWith("https://", true)) continue
        append(text, end, found.range.first)
        withLink(LinkAnnotation.Url(found.value, style)) { append(found.value) }
        end = found.range.last + 1
    }
    append(text, end, text.length)
}
