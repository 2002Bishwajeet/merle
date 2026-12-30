package email.merle.android

import android.view.View
import android.view.ViewGroup
import android.webkit.WebView
import androidx.activity.ComponentActivity
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.test.junit4.v2.createAndroidComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.test.ext.junit.runners.AndroidJUnit4
import email.merle.android.design.MerleTheme
import email.merle.android.reader.MailPage
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class MailPageTest {
    @get:Rule val app = createAndroidComposeRule<ComponentActivity>()

    private fun webView(within: View = app.activity.window.decorView): WebView? = when (within) {
        is WebView -> within
        is ViewGroup -> (0 until within.childCount).firstNotNullOfOrNull { webView(within.getChildAt(it)) }
        else -> null
    }

    /** Ends the process that draws the page, and waits for what takes its place. */
    private fun crash(): WebView? {
        val shown = app.runOnIdle { webView()!! }
        app.runOnUiThread { shown.loadUrl("chrome://crash") }
        app.waitUntil(30_000) { app.runOnUiThread { webView() } !== shown }
        return app.runOnIdle { webView() }
    }

    @Test
    fun aPageThatFailsOnceItsImagesLoadIsGivenUpOnToo() {
        var page by mutableStateOf("<p>Without images</p>")
        app.setContent { MerleTheme { MailPage(page, loadsImages = false) } }
        app.runOnIdle { page = "<p>With images</p>" }
        assertNotNull(crash())
        assertNull(crash())
        app.onNodeWithText("This email can't be shown on this phone.").assertExists()
    }

    @Test
    fun aPageThatEndsItsProcessIsDrawnOnceMoreAndThenGivenUpOn() {
        app.setContent { MerleTheme { MailPage("<p>Hello</p>", loadsImages = false) } }
        assertNotNull(crash())
        assertNull(crash())
        app.onNodeWithText("This email can't be shown on this phone.").assertExists()
    }
}
