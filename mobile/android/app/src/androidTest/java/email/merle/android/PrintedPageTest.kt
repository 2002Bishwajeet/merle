package email.merle.android

import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.webkit.WebResourceRequest
import android.webkit.WebResourceResponse
import android.webkit.WebView
import android.webkit.WebViewClient
import androidx.activity.ComponentActivity
import androidx.core.graphics.get
import androidx.test.ext.junit.rules.ActivityScenarioRule
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import email.merle.android.reader.printedPage
import email.merle.core.AttachedFile
import email.merle.core.Body
import email.merle.core.FileKind
import email.merle.core.OpenedMessage
import java.io.ByteArrayInputStream
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.withTimeout
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class PrintedPageTest {
    @get:Rule val place = TestMail()

    @get:Rule val app = ActivityScenarioRule(ComponentActivity::class.java)

    private val dp = InstrumentationRegistry.getInstrumentation().targetContext.resources.displayMetrics.density

    private fun page(message: OpenedMessage) = printedPage(message, "Bread & <salt>", "Friday 1 January 2027", "Attachments")

    /** Whether these are on [this] page, in this order. */
    private fun String.shows(vararg parts: String) {
        var from = 0
        for (part in parts) {
            val at = indexOf(part, from)
            assertTrue("no $part after $from in\n$this", at >= from)
            from = at + part.length
        }
    }

    /** [page] as a web view that holds nothing back draws it, and what it asked the network for. */
    private suspend fun drawn(page: String): Pair<Bitmap, List<String>> {
        val asked = CopyOnWriteArrayList<String>()
        val done = CompletableDeferred<Bitmap>()
        app.scenario.onActivity { activity ->
            val view = WebView(activity)
            view.webViewClient = object : WebViewClient() {
                override fun shouldInterceptRequest(view: WebView, request: WebResourceRequest): WebResourceResponse? {
                    if (request.url.scheme != "https") return null
                    asked += request.url.toString()
                    return WebResourceResponse("image/png", null, ByteArrayInputStream(ByteArray(0)))
                }

                override fun onPageFinished(view: WebView, url: String?) = view.postVisualStateCallback(
                    0,
                    object : WebView.VisualStateCallback() {
                        override fun onComplete(request: Long) {
                            done.complete(Bitmap.createBitmap(view.width, view.height, Bitmap.Config.ARGB_8888).also { view.draw(Canvas(it)) })
                        }
                    },
                )
            }
            activity.setContentView(view)
            view.loadDataWithBaseURL(null, page, "text/html", "utf-8", null)
        }
        return withTimeout(30_000) { done.await() } to asked
    }

    @Test
    fun aPlainEmailPrintsWithWhoAndWhenAndItsFiles() = onMain {
        val message = place.open(samples = 50u).readerOf("Invoice 218").uiState.until { it.newest?.attachments?.isNotEmpty() == true }.newest!!
        val page = page(message.copy(body = Body.Text(listOf("One <b>\n  two", "Three")), recipients = "To Ada & you"))
        page.shows("<body>", "Bread &amp; &lt;salt&gt;", "Paola Conti", "To Ada &amp; you", "Friday 1 January 2027", "One &lt;b&gt;\n  two", "Three", "Attachments: Invoice 218.pdf", "</body>")
    }

    @Test
    fun anHtmlEmailPrintsAsItIsUnderItsOwnPolicy() = onMain {
        val message = place.open(samples = 50u).readerOf("Two proofs of the winter poster").uiState.until { it.newest?.body is Body.Html }.newest!!
        page(message).shows("Content-Security-Policy", "<body>", "Bread &amp; &lt;salt&gt;", "Atelier Vasseur", "both proofs are ready", "12 quai de la P", "</body>")
    }

    @Test
    fun remoteImagesStayOffThePaperThoughTheReaderShowsThem() = onMain {
        val mail = place.open(samples = 50u)
        val id = mail.readerOf("Two proofs of the winter poster").uiState.until { it.newest?.body is Body.Html }.newest!!.id
        val message = mail.openMessage(id, true)
        assertFalse(drawn((message.body as Body.Html).page).second.isEmpty())
        assertEquals(emptyList<String>(), drawn(page(message)).second)
    }

    /** The email of [html] with a file, as it is on paper. */
    private suspend fun onPaper(html: String): Bitmap {
        val message = place.open(samples = 50u).readerOf("Two proofs of the winter poster").uiState.until { it.newest?.body is Body.Html }.newest!!
        val its = (message.body as Body.Html).page.replaceAfter("<body>", "$html</body></html>")
        val file = AttachedFile(1uL, "Notes.pdf", 9uL, FileKind.DOCUMENT, "application/pdf", here = true, opens = true)
        return drawn(page(message.copy(body = Body.Html(its), attachments = listOf(file)))).first
    }

    /** That the subject and who it is from stand over [html] as over any email. */
    private suspend fun assertLeavesTheTopAlone(html: String) {
        // The subject and the lines under it take more than this.
        fun Bitmap.top() = Bitmap.createBitmap(this, 0, 0, width, (90 * dp).toInt())
        assertTrue(html, onPaper(html).top().sameAs(onPaper("<p>Hello</p>").top()))
    }

    @Test
    fun anEmailCannotCoverWhoItIsFrom() = onMain {
        for (position in listOf("absolute;top:-60px", "fixed;top:0")) {
            assertLeavesTheTopAlone("<div style=\"position:$position;left:0;width:100%;height:400px;z-index:99999;background:#f00\"></div>")
        }
    }

    @Test
    fun anEmailCannotCloseWhatHoldsIt() = onMain {
        assertLeavesTheTopAlone("<li><div><li>x</li></div></li><div style=\"position:absolute;top:0;left:0;width:100%;height:400px;z-index:9;background:#f00\"></div>")
    }

    @Test
    fun anEmailCannotPullItsFilesOverWhoItIsFrom() = onMain {
        for (up in listOf(60, 90, 120, 150)) assertLeavesTheTopAlone("<div style=\"margin-top:-${up}px\"></div>")
    }

    @Test
    fun aFloatingEmailIsNotCoveredByItsFiles() = onMain {
        val picture = onPaper("<table align=\"left\" cellspacing=\"0\" cellpadding=\"0\"><tr><td><div style=\"width:200px;height:300px;background:#f00\"></div></td></tr></table>")
        val red = (0 until picture.height).count { picture[(100 * dp).toInt(), it] == Color.RED }
        assertTrue("$red", red >= (298 * dp).toInt())
    }
}
