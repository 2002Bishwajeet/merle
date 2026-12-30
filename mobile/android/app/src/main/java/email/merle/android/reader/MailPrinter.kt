package email.merle.android.reader

import android.app.Activity
import android.os.Bundle
import android.os.CancellationSignal
import android.os.ParcelFileDescriptor
import android.print.PageRange
import android.print.PrintAttributes
import android.print.PrintDocumentAdapter
import android.print.PrintManager
import android.webkit.WebView

/** Prints pages from [activity], one at a time, through the system's own dialog. */
class MailPrinter(private val activity: Activity) {
    /** The page on its way to paper. Nothing else holds it while it loads. */
    private var paper: WebView? = null

    /** Asks how to print [page] as [name], with nothing from the network on it. */
    fun print(page: String, name: String) {
        paper?.destroy()
        paper = mailWebView(activity, { paper = null }) { drawn ->
            // It says so more than once for some pages.
            if (drawn !== paper || activity.isDestroyed) return@mailWebView
            paper = null
            val pages = Pages(drawn.createPrintDocumentAdapter(name), drawn::destroy)
            activity.getSystemService(PrintManager::class.java).print(name, pages, null)
        }.apply {
            settings.blockNetworkLoads = true
            loadDataWithBaseURL(null, page, "text/html", "utf-8", null)
        }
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
