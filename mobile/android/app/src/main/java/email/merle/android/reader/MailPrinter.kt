package email.merle.android.reader

import android.app.Activity
import android.os.Bundle
import android.os.CancellationSignal
import android.os.ParcelFileDescriptor
import android.print.PageRange
import android.print.PrintAttributes
import android.print.PrintDocumentAdapter
import android.print.PrintManager
import email.merle.android.R
import email.merle.android.design.fileDetails
import email.merle.android.design.fullMoment
import email.merle.core.OpenedMessage
import email.merle.core.paperPage
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

/** Asks how to print [message] through the system's own dialog, once its page is drawn. Nothing from the network gets on it. */
suspend fun Activity.print(message: OpenedMessage) = withContext(Dispatchers.Main) {
    val subject = message.subject ?: getString(R.string.no_subject)
    val files = message.attachments.map { "${it.name}, ${fileDetails(this@print, it)}" }
    val sent = message.date?.let { fullMoment(this@print, it) }
    val page = withContext(Dispatchers.Default) { paperPage(message, subject, sent, files) } ?: return@withContext
    // It says that it is drawn more than once for some pages.
    val isDrawn = CompletableDeferred<Boolean>()
    val paper = mailWebView(this@print, { isDrawn.complete(false) }) { isDrawn.complete(true) }
    var isPrinting = false
    try {
        paper.settings.blockNetworkLoads = true
        paper.loadDataWithBaseURL(null, page, "text/html", "utf-8", null)
        if (!isDrawn.await()) return@withContext
        getSystemService(PrintManager::class.java).print(subject, Pages(paper.createPrintDocumentAdapter(subject), paper::destroy), null)
        isPrinting = true
    } finally {
        if (!isPrinting) paper.destroy()
    }
}

/** What [its] prints, with a word when that is done or given up. */
private class Pages(private val its: PrintDocumentAdapter, private val done: () -> Unit) : PrintDocumentAdapter() {
    override fun onStart() = its.onStart()

    override fun onLayout(old: PrintAttributes?, new: PrintAttributes, cancelled: CancellationSignal, callback: LayoutResultCallback, extras: Bundle?) =
        its.onLayout(old, new, cancelled, callback, extras)

    override fun onWrite(pages: Array<PageRange>, to: ParcelFileDescriptor, cancelled: CancellationSignal, callback: WriteResultCallback) =
        its.onWrite(pages, to, cancelled, callback)

    override fun onFinish() {
        its.onFinish()
        done()
    }
}
