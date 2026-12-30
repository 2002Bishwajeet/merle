package email.merle.android.reader

import android.text.TextUtils.htmlEncode
import email.merle.core.Body
import email.merle.core.OpenedMessage

/**
 * [message] as a page to print: its [subject], who it is from and to, when it is [sent], its text as the reader shows
 * it, and the names of its files after the word for [attachments]. An HTML email keeps its page, but whatever that may
 * load, no remote image gets on the paper, and nothing in it can cover what is around it.
 */
fun printedPage(message: OpenedMessage, subject: String, sent: String, attachments: String): String {
    val sender = listOfNotNull(message.sender.name, message.sender.email.takeIf { it != message.sender.name }).joinToString(", ")
    val lines = listOfNotNull(sender, message.recipients, sent.ifEmpty { null })
    val head = "<div style=\"$INK;$ON_TOP;border-bottom:1px solid #999;margin-bottom:16px;padding-bottom:12px\">" +
        "<div style=\"font-size:20px;font-weight:bold;margin-bottom:8px\">${htmlEncode(subject)}</div>" +
        lines.joinToString("") { "<div>${htmlEncode(it)}</div>" } + "</div>"
    val files = message.attachments.joinToString { it.name }
    val foot = if (files.isEmpty()) "" else "<div style=\"$INK;$ON_TOP;border-top:1px solid #999;margin-top:16px;padding-top:12px\">${htmlEncode("$attachments: $files")}</div>"
    return when (val body = message.body) {
        is Body.Html -> body.page.replaceFirst("<head>", "<head>$POLICY").replaceFirst("<body>", "<body>$head$HOLDER").let { page ->
            val end = page.lastIndexOf("</body>").takeIf { it >= 0 } ?: page.length
            page.substring(0, end) + "</section>" + foot + page.substring(end)
        }
        is Body.Text -> "<!doctype html><html><head>$POLICY<meta charset=\"utf-8\"></head><body>$head" + body.paragraphs.joinToString("") { "<p style=\"$INK;white-space:pre-wrap;overflow-wrap:anywhere\">${htmlEncode(it)}</p>" } + "$foot</body></html>"
        is Body.NotDownloaded -> error("There is no text to print.")
    }
}

/** Holds beside any other policy the page has. */
private const val POLICY = "<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; img-src data:; style-src 'unsafe-inline'\">"

/** Keeps an email's layers, margins and floats to itself. Rust leaves no section in one, so nothing in it closes this. */
private const val HOLDER = "<section style=\"display:flow-root;position:relative;z-index:0\">"
private const val ON_TOP = "position:relative;z-index:1;background:#fff"
private const val INK = "font:14px/1.5 sans-serif;color:#000"
