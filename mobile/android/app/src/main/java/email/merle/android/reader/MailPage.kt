package email.merle.android.reader

import android.annotation.SuppressLint
import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.view.ViewGroup.LayoutParams
import android.webkit.CookieManager
import android.webkit.RenderProcessGoneDetail
import android.webkit.WebResourceRequest
import android.webkit.WebSettings
import android.webkit.WebView
import android.webkit.WebViewClient
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.viewinterop.AndroidView
import email.merle.android.R
import email.merle.android.design.lightColors
import email.merle.android.design.reading

/**
 * An HTML email. Rust made [page] safe and gave it a policy that lets nothing run; the web view holds to it as well:
 * no scripts, no files, nothing kept, no network unless its images are to load, and links open outside the app.
 *
 * A page that ends the process drawing it, by its size for one, is drawn once more and then given up on.
 */
@Composable
fun MailPage(page: String, loadsImages: Boolean, modifier: Modifier = Modifier) {
    var deaths by remember(page) { mutableIntStateOf(0) }
    // The web view outlives the page it was made for.
    val died by rememberUpdatedState({ deaths += 1 })
    if (deaths > 1) {
        // On the white the dark keeps for a page, so never in the theme's own ink.
        Text(stringResource(R.string.page_failed), modifier, lightColors.onSurfaceVariant, style = reading)
        return
    }
    key(deaths) {
        AndroidView(
            factory = { context -> mailWebView(context) { died() } },
            modifier = modifier,
            update = { view ->
                view.settings.blockNetworkLoads = !loadsImages
                if (view.tag != page) {
                    view.tag = page
                    view.loadDataWithBaseURL(null, page, "text/html", "utf-8", null)
                }
            },
            onRelease = WebView::destroy,
        )
    }
}

@SuppressLint("SetJavaScriptEnabled")
private fun mailWebView(context: Context, died: () -> Unit) = WebView(context).apply {
    layoutParams = LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.WRAP_CONTENT)
    isVerticalScrollBarEnabled = false
    CookieManager.getInstance().setAcceptCookie(false)
    settings.apply {
        javaScriptEnabled = false
        allowFileAccess = false
        allowContentAccess = false
        cacheMode = WebSettings.LOAD_NO_CACHE
        mixedContentMode = WebSettings.MIXED_CONTENT_NEVER_ALLOW
        // A page wider than the phone is made to fit it.
        useWideViewPort = true
        loadWithOverviewMode = true
    }
    webViewClient = object : WebViewClient() {
        override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest): Boolean {
            if (request.hasGesture() && opens(request.url)) {
                try {
                    context.startActivity(Intent(Intent.ACTION_VIEW, request.url).addCategory(Intent.CATEGORY_BROWSABLE))
                } catch (_: ActivityNotFoundException) {
                    // No app on this phone opens such a link.
                }
            }
            return true
        }

        override fun onRenderProcessGone(view: WebView, detail: RenderProcessGoneDetail): Boolean {
            died()
            return true
        }
    }
}

fun opens(url: Uri): Boolean = url.scheme?.lowercase() in setOf("http", "https", "mailto")
