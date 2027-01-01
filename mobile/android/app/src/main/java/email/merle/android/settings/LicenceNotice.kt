package email.merle.android.settings

import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.TextLinkStyles
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.withLink

/** A piece of THIRD_PARTY_NOTICES.md, whose tables are wider than a phone: each row is shown on its own. */
sealed interface LicenceNotice {
    data class Heading(val words: String) : LicenceNotice

    data class Text(val words: String) : LicenceNotice

    data class Code(val source: String, val licence: String) : LicenceNotice
}

fun licenceNotices(markdown: String): List<LicenceNotice> {
    val lines = markdown.lines().filter(String::isNotBlank)
    return lines.mapIndexedNotNull { position, line ->
        val cells = line.split(" | ").map { it.trim('|', ' ') }
        when {
            line.startsWith("#") -> LicenceNotice.Heading(line.trim('#', ' '))
            !line.startsWith("|") -> LicenceNotice.Text(line)
            // The names of the columns, and the rule under them.
            line.startsWith("|--") || lines.getOrNull(position + 1)?.startsWith("|--") == true -> null
            cells.size < 3 -> LicenceNotice.Text(line)
            else -> LicenceNotice.Code(cells.subList(1, cells.size - 1).joinToString(" | "), cells.last())
        }
    }
}

private val link = Regex("""\[([^]]+)]\(([^)]+)\)""")

/** [markdown] of one line, of which only the links are kept. */
fun lineOf(markdown: String, links: TextLinkStyles): AnnotatedString = buildAnnotatedString {
    var end = 0
    val plain = { from: Int, to: Int -> markdown.substring(from, to).replace("`", "").replace("**", "") }
    for (found in link.findAll(markdown)) {
        append(plain(end, found.range.first))
        withLink(LinkAnnotation.Url(found.groupValues[2], links)) { append(found.groupValues[1]) }
        end = found.range.last + 1
    }
    append(plain(end, markdown.length))
}
